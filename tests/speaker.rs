//! Who speaks: names in a message, the order of the choice, and what a
//! conversation that has the room already does not get again.
mod common;
use common::Fx;
use seogo::everyone::{self, Asked};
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
    let at = t.find("room:").unwrap_or_else(|| panic!("{t}"));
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
    assert!(absent.contains("(0003). Do not answer as them.") && card(&c.text).contains("who was called too and is not in this room: "), "{absent}");
    assert_eq!(ask(&fx, &[], &[], Some("Ada and Dee, look at this."), None).unwrap().ids, Some(vec![]));
    // perhaps
    let c = ask(&fx, &[], &[], Some("I saw Ada there."), None).unwrap();
    assert!(
        card(&c.text).contains("Perhaps the message means: ")
            && card(&c.text).contains("(0001). If it calls them, load their texts: context_bundle(name=\"room\", id=\"01\", ids=[\"0001\"])."),
        "{}",
        c.text
    );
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

/// The answer to an agent that says nothing about what it has.
fn agent(fx: &Fx, name: &str, id: &str, ids: &[&str], message: Option<&str>, pick: Option<usize>) -> tools::Chosen {
    let people = own(ids);
    let req = bundle::Request { name, target: id, people: &people, brief: true, ..Default::default() };
    tools::bundle_chosen(&fx.ws, &req, &Ask { message, pick }).unwrap()
}

/// The next person of a prepared room: only their texts come, and the call for it is on the card.
#[test]
fn another_person_comes_without_the_room() {
    let fx = fx("");
    let first = agent(&fx, "session", "01", &["0001"], None, None).text;
    let next = "context_bundle(name=\"room\", id=\"01\", ids=[\"<id or name>\"]) (several at once in ids; not those whose texts you still see)";
    assert!(first.starts_with("# Room card: Dev") && first.contains("# Rules") && card(&first).contains(next), "{first}");
    assert!(card(&first).contains("do not ask for all of it again") && card(&first).contains(&format!("This text is {}.", code(&first))), "{first}");
    let whole = |t: &str| ["# Dev room", "# Rules", "# People", "room ready"].iter().any(|w| t.contains(w));
    // named, called in the message, or at random
    for (ids, message, pick, n) in [
        (&["0002"][..], None, None, 1),
        (&["0001", "0002"], None, None, 2),
        (&[], Some("Ada, how are you?"), None, 1),
        (&[], None, Some(1), 1),
        (&["0001"], None, Some(1), 2),
    ] {
        let c = agent(&fx, "room", "01", ids, message, pick);
        let t = &c.text;
        assert!(t.starts_with("# Speaker card: Dev\n\n- This brings people only, not the room \"Dev\"") && !whole(t), "{t}");
        assert_eq!(t.matches("\n## PROFILE.md").count(), n, "{t}");
        assert!(card(t).len() < 800 && !card(t).contains("room:"), "{t}");
        // what comes in parts goes on in the text that the ids give
        if let Some(ids) = &c.ids {
            let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
            assert_eq!(agent(&fx, "room", "01", &ids, None, None).text, c.steady);
            assert_eq!(t[c.card..], c.steady[c.steady_offset(c.card)..]);
        }
    }
    // nobody for certain: only that, and who may be meant, with the call that brings them
    let c = agent(&fx, "room", "01", &[], Some("I saw Ada there."), None);
    assert!(c.text.contains("calls nobody for certain") && c.text.contains("ids=[\"0001\"])") && c.text.len() < 1000 && !whole(&c.text), "{}", c.text);
    // the session always brings the room, and so does a call for nobody or one that says it has nothing
    assert!(whole(&agent(&fx, "session", "01", &[], Some("Ada, how are you?"), None).text));
    assert!(whole(&agent(&fx, "room", "01", &[], None, None).text));
    let people = own(&["0002"]);
    let nothing = bundle::Request { name: "room", target: "01", people: &people, ..Default::default() };
    assert!(whole(&tools::bundle_with(&fx.ws, &nothing).unwrap()));
    // what else the conversation has is no reason to send the room, unless it is another one by now
    let has = |have: &[&str]| {
        let (people, have) = (own(&["0002"]), own(have));
        let req = bundle::Request { name: "room", target: "01", people: &people, have: &have, brief: true, ..Default::default() };
        tools::bundle_with(&fx.ws, &req).unwrap()
    };
    for have in [&[&code(&first)[..], "0001"][..], &["0001"], &[&code(&first)]] {
        assert!(has(have).starts_with("# Speaker card: Dev") && !whole(&has(have)), "{have:?}");
    }
    assert!(whole(&has(&["room:00000000"])));
    // where no other bundle prepares the room this one does
    let alone = fx.read("seogo.toml").replacen("wrap = \"room\"\n", "", 1);
    fx.write("seogo.toml", &alone);
    assert!(whole(&agent(&reopen(fx), "room", "01", &["0002"], None, None).text));
}

/// Somebody of another room is a guest: the rules stay those of the chat, and its own room is what
/// is prepared again when no card is left.
#[test]
fn a_guest_does_not_bring_the_rules_of_their_room() {
    let t = agent(&fx(""), "room", "02", &["0003"], None, None).text;
    let line = card(&t).lines().nth(2).unwrap();
    for s in
        ["The room of this chat may be another one", "whichever room it is", "how name labels look", "context_bundle(name=\"session\", id=<its name>, ids=["]
    {
        assert!(line.contains(s), "{s}: {t}");
    }
    assert!(!line.contains("id=\"02\""), "{t}");
    // asked for in the room of the chat: how to bring them; and a guest is no reason to refuse `have`
    let fx = fx("");
    let ask = |people: &[&str], have: &[&str]| {
        let (people, have) = (own(people), own(have));
        tools::bundle_with(&fx.ws, &bundle::Request { name: "session", target: "02", people: &people, have: &have, brief: true, ..Default::default() })
    };
    let e = ask(&["0001"], &[]).unwrap_err();
    assert!(e.contains("context_bundle(name=\"room\", id=\"01\", ids=[\"0001\"]) brings them as a guest"), "{e}");
    ask(&["0003"], &["0001"]).unwrap();
}

/// Five who are together come in one call, by their ids and by their names in a message.
#[test]
fn five_people_come_in_one_call() {
    let ids = ["0001", "0002", "0003", "0004", "0005"];
    let fx = large(&["0001", "0002", "0003", "0004", "0005", "0006", "0007"].map(|i| (i, "", true)));
    let session = "name = \"session\"\ntarget = \"room\"\n";
    let config = fx.read("seogo.toml");
    assert!(config.contains(session));
    let wrapped = config.replace(session, "name = \"room\"\ntarget = \"room\"\n");
    fx.write("seogo.toml", &format!("{wrapped}\n[[bundles]]\n{session}wrap = \"room\"\n[[bundles.cases]]\n"));
    let fx = reopen(fx);
    let by_ids = agent(&fx, "room", "01.md", &ids, None, None).text;
    let by_name = agent(&fx, "room", "01.md", &[], Some("Name0001, Name0002, Name0003, Name0004, Name0005, what do you think?"), None);
    assert_eq!(by_name.ids, Some(own(&ids)));
    for t in [&by_ids, &by_name.text] {
        assert!(t.starts_with("# Speaker card: ") && ids.iter().all(|i| t.contains(&format!("\n# {i}\n"))) && !t.contains("# 0006"), "{t}");
    }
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

/// Whether a message asks everyone for an opinion.
#[test]
fn a_question_to_everyone_is_known_by_its_words() {
    let mut wrong = Vec::new();
    for line in include_str!("fixtures/speaker/everyone.txt").lines().filter(|l| !l.starts_with('#')) {
        let (want, message) = line.split_once('|').unwrap();
        let got = match everyone::asks(&message.trim().replace("\\n", "\n"), 3) {
            Some(Asked::All) => "all",
            Some(Asked::Others) => "others",
            None => "",
        };
        if got != want.trim() {
            wrong.push(format!("{line}\n    got: {got}"));
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
    // a number counts when it is that of the people
    assert_eq!((everyone::asks("Both of you, what do you think?", 2), everyone::asks("All three of you, what do you think?", 4)), (Some(Asked::All), None));
    // quoted text and code are of somebody else
    for quoted in ["```\nWhat does everyone think?\n```\nTranslate this.", "> What does everyone think?\nAnswer this mail."] {
        assert_eq!(everyone::asks(quoted, 3), None, "{quoted}");
    }
}

/// The room Dev, whose document lets everyone answer.
fn marked(lines: &str) -> Fx {
    let fx = fx(lines);
    let doc = fx.read("rooms/01-dev.md");
    fx.write("rooms/01-dev.md", &format!("{doc}\n- Who answers: as asked {}\n", everyone::MARK));
    reopen(fx)
}

const ALL: Option<&str> = Some("What does everyone think?");

#[test]
fn a_question_to_everyone_is_answered_by_everyone_where_the_room_allows_it() {
    let both = Some(own(&["0001", "0002"]));
    let fx1 = marked("");
    let c = ask(&fx1, &[], &[], ALL, None).unwrap();
    assert_eq!((texts(&c.text), &c.ids), ((true, true), &both), "{}", c.text);
    let k = card(&c.text);
    assert!(k.contains(", everyone in this room, for the message asks everyone\n- Next: answer as each of the speakers, one after another"), "{k}");
    assert!(k.contains("also those who have answered before") && !k.contains("seogo says who answers") && !k.contains("to hear more"), "{k}");
    // who has answered speaks again, and their texts are not sent twice
    let c = ask(&fx1, &[], &["0001"], ALL, None).unwrap();
    assert!(c.ids == both && texts(&c.text) == (false, true) && card(&c.text).contains("(0001), "), "{}", c.text);
    // only spoken about: everyone. Spoken to: that person
    assert_eq!(ask(&fx1, &[], &[], Some("Ada Lovelace is right. What does everyone think?"), None).unwrap().ids, both);
    assert_eq!(ask(&fx1, &[], &[], Some("Ada, sum up what everyone thinks. What do you all think?"), None).unwrap().ids, Some(own(&["0001"])));
    // the others, and when there are none left everyone
    let others = Some("What do the others think?");
    let c = ask(&fx1, &[], &["0001"], others, None).unwrap();
    assert!(c.ids == Some(own(&["0002"])) && card(&c.text).contains("1 of the 2 people in this room, for the message asks the others"), "{}", c.text);
    assert!(!card(&c.text).contains("to hear more") && !card(&c.text).contains("answered before"), "{}", c.text);
    let c = ask(&fx1, &[], &["0001", "0002"], others, None).unwrap();
    assert!(c.ids == both && card(&c.text).contains("everyone in this room, for the message asks the others"), "{}", c.text);
    // the caller names who speaks, or how many
    assert_eq!(ask(&fx1, &["0002"], &[], ALL, None).unwrap().ids, None);
    assert_eq!(ask(&fx1, &[], &[], ALL, Some(1)).unwrap().ids.unwrap().len(), 1);
    // a rule of the room wins, and without the comment nothing changes
    for (fx, n) in [(marked("pick_random = 1"), 1), (marked("people = \"full\""), 0), (fx(LEAD), 1)] {
        let c = ask(&fx, &[], &[], ALL, None).unwrap();
        assert!(c.ids.as_ref().is_some_and(|i| i.len() == n) && !c.text.contains("asks everyone"), "{}", c.text);
    }
}

/// The people of a large room: (id, what they know, working).
fn large(people: &[(&str, &str, bool)]) -> Fx {
    let fx = common::fixture();
    let mut log = String::new();
    for (id, about, working) in people {
        log += &format!("{}\n", serde_json::json!({"date": "2026-01-01", "op": "hire", "id": id, "name": format!("Name{id}"), "about": about}));
        if !working {
            log += &format!("{}\n", serde_json::json!({"date": "2026-01-02", "op": "pause", "id": id}));
        }
    }
    fx.write("staff.jsonl", &log);
    fx.write("rooms/01.md", &format!("# Hall\n\n- Who answers: as asked {}\n", everyone::MARK));
    fx.write("seogo.toml", include_str!("fixtures/speaker/large.toml"));
    reopen(fx)
}

#[test]
fn a_large_room_answers_with_three_people() {
    let ids = |fx: &Fx, have: &[&str], message: &str| {
        let c = ask(fx, &[], have, Some(message), None).unwrap();
        (c.ids.unwrap(), card(&(c.text + "\n# End")).to_string())
    };
    let plain: Vec<(&str, &str, bool)> = ["0001", "0002", "0003", "0004", "0005"].iter().map(|i| (*i, "", true)).collect();
    // five who work are not many, and who rests is not counted
    let five = large(&[&plain[..], &[("0006", "", false)]].concat());
    let (all, _) = ids(&five, &[], ALL.unwrap());
    assert_eq!(all, own(&["0001", "0002", "0003", "0004", "0005"]));
    let six = large(&[&plain[..], &[("0006", "", false), ("0007", "", true)]].concat());
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..60 {
        let (some, card) = ids(&six, &[], ALL.unwrap());
        assert!(some.len() == 3 && !some.contains(&"0006".to_string()), "{some:?}");
        assert!(card.contains("3 of the 6 people in this room, for the message asks everyone") && card.contains("ask what the others think."), "{card}");
        assert!(
            card.contains(
                "When a later message asks everyone or the others, call context_bundle(name=\"session\", id=\"01.md\", for=\"<that message>\", have=[\"room:"
            ),
            "{card}"
        );
        seen.extend(some);
    }
    assert_eq!(seen.len(), 6, "{seen:?}");
    // the others: nobody twice, and three of all again when nobody is left
    for _ in 0..20 {
        assert_eq!(ids(&six, &["0001", "0002"], "What do the others think?").0.iter().filter(|i| ["0001", "0002"].contains(&i.as_str())).count(), 0);
        // those who have answered come only when there are too few without them
        let some = ids(&six, &["0001", "0002", "0003", "0004"], ALL.unwrap()).0;
        assert!(some.contains(&"0005".into()) && some.contains(&"0007".into()) && some.len() == 3, "{some:?}");
    }
    assert_eq!(ids(&six, &["0001", "0002", "0003", "0004", "0005", "0007"], "What do the others think?").0.len(), 3);
    // two know the same about it, another one something else: not the two alone
    let know = [("0001", "stamps and paper", true), ("0002", "stamps and paper", true), ("0003", "printing presses", true)];
    let hall = large(&[&know[..], &["0004", "0005", "0006", "0007"].map(|i| (i, "opinions of everyone", true))].concat());
    let mut third = std::collections::BTreeSet::new();
    for _ in 0..60 {
        let some = ids(&hall, &[], "Stamps on paper or the printing presses? What does everyone think?").0;
        assert!(some[..2].contains(&"0003".into()) && (some[..2].contains(&"0001".into()) || some[..2].contains(&"0002".into())), "{some:?}");
        third.insert(some[2].clone());
    }
    assert!(third.len() > 2, "{third:?}");
}
