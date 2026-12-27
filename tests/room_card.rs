//! The card and the order of a bundle in a workspace with people, and what a
//! large room leaves out. `bundle.rs` has the texts without a card.
mod common;
use common::Fx;
use seogo::{bundle, store::Workspace, tools};
use serde_json::Value;

/// The team fixture with the rule sections and bundles of `bundles.toml`.
fn fx(edit: impl Fn(String) -> String) -> Fx {
    let fx = common::fixture();
    fx.write("RULES.md", include_str!("fixtures/RULES.md"));
    // the other tests look for the texts of people, so the fixture asks for all of them
    let team = fx.read("seogo.toml").replace("people = \"full\"\n", "");
    let cfg = edit(team + include_str!("fixtures/bundles.toml"));
    fx.write("seogo.toml", &cfg);
    let ws = Workspace::open(fx.root(), None).unwrap();
    Fx { ws, ..fx }
}

fn text(fx: &Fx, name: &str, people: &[&str], include: &[&str]) -> Result<String, String> {
    let own = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    tools::bundle(&fx.ws, name, "01", &own(people), &own(include))
}

/// The card: everything before the target's own heading.
fn card(t: &str) -> &str {
    let end = t[1..].find("\n# ").expect("a heading after the card");
    &t[..end + 1]
}

/// Every one of these is in the text, in this order.
fn in_order(t: &str, parts: &[&str]) {
    let mut at = 0;
    for p in parts {
        at += t[at..].find(p).unwrap_or_else(|| panic!("{p:?} is missing or too early in:\n{t}")) + p.len();
    }
}

/// Settings for the first case of the bundle "room".
fn room_case(c: String, lines: &str) -> String {
    c.replacen("footer = \"room ready\"\n", &format!("footer = \"room ready\"\n{lines}\n"), 1)
}

fn reopen(fx: Fx) -> Fx {
    let ws = Workspace::open(fx.root(), None).unwrap();
    Fx { ws, ..fx }
}

/// A `RULES.md` that is longer than a file of `pick_docs` may be.
fn long_rules(fx: Fx) -> Fx {
    fx.write("RULES.md", &format!("{}\n{}", include_str!("fixtures/RULES.md"), "More of it.\n".repeat(1000)));
    let ws = Workspace::open(fx.root(), None).unwrap();
    Fx { ws, ..fx }
}

#[test]
fn a_room_is_prepared_with_basics_and_a_named_person_comes_whole() {
    let fx = fx(|c| c);
    let t = text(&fx, "session", &[], &[]).unwrap();
    in_order(
        &t,
        &[
            "# Room card: Dev\n",
            "\n\n# Dev room\n",
            "\n\n# Rules\n\n## Talking",
            "## Photos",
            "\n\n# People\n\n",
            "Ada Lovelace (0001)",
            "(0002)",
            "room ready\n",
        ],
    );
    let c = card(&t);
    for s in ["not chosen yet", "context_bundle(name=\"session\", id=\"01\", ids=", "before you write", "name label", "truncated"] {
        assert!(c.contains(s), "{s}: {c}");
    }
    assert!(!t.contains("Likes tea.") && !t.contains("Keeps files plain.") && t.contains("Never write as a person from such a line alone"), "{t}");
    // one card, also when a bundle wraps another
    assert_eq!(t.matches("# Room card").count(), 1);
    assert!(t.ends_with("\n\nroom ready\n") && !t.contains("\n\n\n\n"), "{t}");
    let t = text(&fx, "session", &["0002"], &[]).unwrap();
    let c = card(&t);
    assert!(c.contains("(0002), as asked for with ids") && !c.contains("(0001)"), "{c}");
    in_order(&t, &["# People", "(0001)", "(0002-bora)", "Likes tea.", "room ready\n"]);
    assert!(!t.contains("(0001-ada)\n\n## PROFILE.md"), "only the named one: {t}");
}

#[test]
fn a_folder_can_ask_for_everyone_and_one_member_needs_no_choice() {
    let all = fx(|c| room_case(c, "people = \"full\""));
    let t = text(&all, "session", &[], &[]).unwrap();
    assert!(card(&t).contains("everyone in this room") && t.matches("Likes tea.").count() == 2 && !t.contains("# People"), "{t}");
    let home = tools::bundle(&fx(|c| c).ws, "room", "home", &[], &[]).unwrap();
    assert!(home.contains("Voice: short and direct.") && !home.contains("not chosen yet"), "{home}");
}

#[test]
fn basics_come_from_fields_and_stay_short() {
    let voice = |c: String| c.replacen("extract = [", "extract = [{ field = \"voice\", doc = \"PROFILE.md\", pattern = '^- Voice:\\s*(.+)$' }, ", 1);
    let line = |fx: &Fx| {
        let t = text(fx, "room", &[], &[]).unwrap();
        t.lines().find(|l| l.starts_with("- ") && l.contains("Ada Lovelace (0001)")).unwrap().to_string()
    };
    assert!(line(&fx(|c| c)).ends_with("Ada Lovelace (0001)"), "no field: only the label and the id");
    assert!(line(&fx(voice)).ends_with("Ada Lovelace (0001): short and direct."));
    // the order of the setting, and other fields
    let own = fx(|c| voice(c) + "\n[persona]\nbasics = [\"name\", \"gone\", \"voice\"]\n");
    assert!(line(&own).ends_with("(0001): Ada Lovelace; short and direct."));
    // a long one is cut, between characters
    let p = own.read("people/0001-ada/PROFILE.md").replace("short and direct.", &"\u{AC00}".repeat(300));
    own.write("people/0001-ada/PROFILE.md", &p);
    let l = line(&Fx { ws: Workspace::open(own.root(), None).unwrap(), ..own });
    assert!(l.len() <= 300 && l.ends_with("..."), "{} {l}", l.len());
    // doctor says when there is nothing to choose by
    let says = |fx: &Fx| seogo::setup::doctor(&fx.ws)["items"].as_array().unwrap().iter().any(|i| i["check"] == "persona basics");
    assert!(says(&fx(|c| c)) && !says(&fx(voice)));
}

#[test]
fn a_large_room_shows_who_leads() {
    let lead = "max_basics = 1\nlead_where = { field = \"lead\", eq = true }";
    let t = text(&fx(|c| room_case(c, lead)), "room", &[], &[]).unwrap();
    let people = &t[t.find("# People").unwrap()..];
    assert!(people.contains("of 2 people") && people.contains("(0001)") && !people.contains("(0002)"), "{t}");
    // nobody leads: only how many there are and how to look
    let t = text(&fx(|c| room_case(c, "max_basics = 1")), "room", &[], &[]).unwrap();
    assert!(
        !t.contains("# People")
            && card(&t).contains("2 people")
            && card(&t).contains("node_related(id=\"01\", type=\"room\", relation=\"<-in_room\", related_type=\"person\") lists them"),
        "{t}"
    );
}

#[test]
fn a_marked_stretch_of_the_room_is_left_out() {
    let with = |mark: fn(&str) -> String| {
        let fx = fx(|c| c);
        fx.write("rooms/01-dev.md", &mark(&fx.read("rooms/01-dev.md")));
        let ws = Workspace::open(fx.root(), None).unwrap();
        Fx { ws, ..fx }
    };
    let both = |t: &str| t.replacen("| folder", "<!-- seogo:omit begin -->\n| folder", 1) + "<!-- seogo:omit end -->\nAfter it.\n";
    let fx1 = with(both);
    let t = text(&fx1, "room", &[], &[]).unwrap();
    assert!(!t.contains("| folder") && !t.contains("seogo:omit") && t.contains("- Members: 2") && t.contains("After it."), "{t}");
    let c = card(&t);
    assert!(c.contains("node_get(id=\"01\", type=\"room\", docs=[\"body\"])") && c.contains("a name in ids"), "{c}");
    assert_eq!(tools::check(&fx1.ws).unwrap()["ok"], true, "the list still counts as the member table");
    // markers that do not pair change nothing, and the check says so
    let fx2 = with(|t| t.replacen("| folder", "<!-- seogo:omit begin -->\n| folder", 1));
    assert!(text(&fx2, "room", &[], &[]).unwrap().contains("| folder"));
    let v = tools::check(&fx2.ws).unwrap();
    let w: Vec<&str> = v["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).filter(|w| w.contains("seogo:omit")).collect();
    assert!(w.len() == 1 && w[0].contains("room 01") && w[0].contains("nothing is left out"), "{v}");
}

#[test]
fn without_people_or_with_plain_there_is_no_card() {
    let with = text(&fx(|c| c), "session", &[], &[]).unwrap();
    let off = text(&fx(|c| c + "\n[persona]\nenabled = false\n"), "session", &[], &[]).unwrap();
    let plain = text(&fx(|c| c.replace("wrap = \"room\"\n", "wrap = \"room\"\nlayout = \"plain\"\n")), "session", &[], &[]).unwrap();
    assert!(with.contains("# Room card") && !off.contains("# Room card"));
    assert_eq!(off, plain);
    assert!(off.starts_with("## Talking"));
    // the bundle that is asked for decides
    let fx1 =
        fx(|c| c.replace("name = \"room\"\ntarget = \"room\"\n[[bundles.cases]]", "name = \"room\"\ntarget = \"room\"\nlayout = \"plain\"\n[[bundles.cases]]"));
    assert!(text(&fx1, "session", &[], &[]).unwrap().contains("# Room card"));
    assert!(!text(&fx1, "room", &[], &[]).unwrap().contains("# Room card"));
}

#[test]
fn sizes_and_the_check_see_the_same_text() {
    let fx = fx(|c| c);
    let t = text(&fx, "session", &[], &[]).unwrap();
    let req = bundle::Request { name: "session", target: "", people: &[], include: &[], ..Default::default() };
    let v = tools::bundle_sizes(&fx.ws, "session", Some("01"), &req).unwrap();
    assert_eq!(v["targets"][0]["bytes"], t.len(), "{v}");
    let parts = v["targets"][0]["parts"].as_array().unwrap();
    assert_eq!(parts.iter().map(|p| p["bytes"].as_u64().unwrap()).sum::<u64>(), t.len() as u64, "{v}");
    assert!(["card", "people", "rules"].iter().all(|n| parts.iter().any(|p| p["part"] == *n)), "{v}");
}

#[test]
fn a_long_list_is_left_out_and_named() {
    // a short file: at the very end
    let t = text(&fx(|c| c), "lounge", &[], &[]).unwrap();
    in_order(&t, &["# Room card: Dev", "# Dev room", "# People", "Welcome.", "# RULES.md", "Never change a face."]);
    assert!(!t.contains("members available"), "the card says it: {t}");
    let long = long_rules(fx(|c| c));
    let t = text(&long, "lounge", &[], &[]).unwrap();
    let c = card(&t);
    assert!(c.contains("RULES.md (") && c.contains("include=[\"RULES.md\"]"), "{c}");
    assert!(!t.contains("Never change a face."), "{t}");
    // with somebody named there is nothing to choose from
    let t = text(&long, "lounge", &["0001"], &[]).unwrap();
    assert!(!t.contains("RULES.md"), "{t}");
    let t = text(&fx(|c| c), "lounge", &["0001"], &[]).unwrap();
    assert!(t.contains("# People") && !t.contains("# RULES.md"), "{t}");
    // on request, also next to a person
    assert!(text(&long, "lounge", &[], &["RULES.md"]).unwrap().contains("Never change a face."));
    let t = text(&long, "lounge", &["0001"], &["RULES.md"]).unwrap();
    in_order(&t, &["Welcome.", "Likes tea.", "# RULES.md", "Never change a face."]);
    let e = text(&long, "lounge", &["0001"], &["OTHER.md"]).unwrap_err();
    assert!(e.contains("RULES.md"), "{e}");
}

#[test]
fn the_workspace_writes_its_own_card() {
    let fx = long_rules(fx(|c| c + "\n[persona]\ncard = \"Room {room}. Who: {speakers}. Then {next}\"\n"));
    let t = text(&fx, "lounge", &[], &[]).unwrap();
    assert!(t.starts_with("# Room card: Dev\n\nRoom Dev. Who: ") && !card(&t).contains("name label"), "{t}");
    assert!(card(&t).contains("nor for agents given only a coding task."), "{t}");
    // what is missing is said all the same
    assert!(card(&t).contains("include=[\"RULES.md\"]"), "{t}");
}

#[test]
fn a_part_starts_where_the_one_before_ended() {
    // the card is the same however the answer is cut
    let fx = fx(|c| c);
    let full = text(&fx, "session", &[], &[]).unwrap();
    let (mut at, mut joined) = (0, String::new());
    loop {
        let (part, next) = seogo::server::text_part(&full, at, 300);
        joined.push_str(part);
        match next {
            Some(n) => at = n,
            None => break,
        }
    }
    assert_eq!(joined, full);
}

#[test]
fn wrong_settings_are_refused() {
    for (from, to, want) in [
        ("[[bundles]]\n", "[[bundles]]\nlayout = \"cards\"\n", "layout must be card or plain"),
        ("people = \"full\"\n", "people = \"all\"\n", "people must be basic or full"),
        ("people = \"full\"\n", "lead_where = { field = \"lead\", like = 1 }\n", "bundle room: lead_where: "),
    ] {
        let fx = common::fixture();
        fx.write("seogo.toml", &fx.read("seogo.toml").replacen(from, to, 1));
        let e = Workspace::open(fx.root(), None).and_then(|w| w.config().map(|_| ())).unwrap_err();
        assert!(e.contains(want), "{e}");
    }
}

#[test]
fn the_fixture_check_still_passes() {
    let v: Value = tools::check(&fx(|c| c).ws).unwrap();
    assert_eq!(v["ok"], true, "{v}");
}

#[test]
fn a_missing_document_is_found_while_nobody_is_named() {
    let fx = fx(|c| c);
    // one of the others: the room goes on, and says it where that person speaks
    fx.write("people/0002-bora/NOTES.md", "\n");
    let fx = reopen(fx);
    assert!(text(&fx, "room", &[], &[]).is_ok());
    let t = text(&fx, "room", &["0002"], &[]).unwrap();
    assert!(t.contains("(NOTES.md of this person is missing or empty)") && t.contains("Voice: short and direct."), "{t}");
    let v = tools::check(&fx.ws).unwrap();
    let said: Vec<&str> = v["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).filter(|w| w.starts_with("NOTES.md is missing")).collect();
    assert!(v["ok"] == true && said.len() == 1, "{v}");
    // the first says who that is
    fx.write("people/0002-bora/PROFILE.md", "\n");
    let fx = reopen(fx);
    assert!(text(&fx, "room", &[], &[]).unwrap_err().contains("PROFILE.md missing or empty"));
    assert_eq!(tools::check(&fx.ws).unwrap()["ok"], false);
}

/// Only what a call shows can fail it.
#[test]
fn a_document_that_a_call_does_not_need_does_not_stop_it() {
    let has = |t: Result<String, String>, s: &str| assert!(t.as_ref().is_ok_and(|t| t.contains(s)), "{s}: {t:?}");
    let fx = fx(|c| c.replacen("pick = true\n", "pick = true\nrequire_docs = true\n", 1));
    fx.write("people/0001-ada/MEMORY.md", "Only Ada has this.\n");
    let _ = std::fs::remove_file(fx.root().join("people/0002-bora/MEMORY.md"));
    let fx = reopen(fx);
    has(text(&fx, "room", &["0001"], &["MEMORY.md"]), "Only Ada has this.");
    has(text(&fx, "room", &["0002"], &["MEMORY.md"]), "(MEMORY.md of this person is missing or empty)");
    // without a name it is not included, and the card says so
    has(text(&fx, "room", &[], &["MEMORY.md"]), "Not included, because nobody is named in ids: MEMORY.md.");
    fx.write("people/0002-bora/PROFILE.md", "\n");
    let fx = reopen(fx);
    has(text(&fx, "room", &["0001"], &[]), "Voice: short and direct.");
    has(text(&fx, "lounge", &[], &[]), "# Room card");
    assert!(text(&fx, "room", &["0002"], &[]).unwrap_err().contains("PROFILE.md missing or empty"));
}

#[test]
fn a_card_shows_only_people_who_work_now() {
    // "hall" has every person as a member, also those who left
    let hall = |more: &str| {
        let hall = format!("\n[[bundles]]\nname = \"hall\"\ntarget = \"room\"\n[[bundles.cases]]\nmembers_all = \"person\"\ndocs = [\"PROFILE.md\"]\n{more}\n");
        fx(|c| c + &hall)
    };
    let fx1 = hall("");
    let s = fx1.ws.snapshot().unwrap();
    let (now, gone): (Vec<_>, Vec<_>) = s.graph.of_type("person").map(|(_, n)| n).partition(|n| n.get_str("status") == "active");
    assert!(!now.is_empty() && !gone.is_empty());
    for t in [text(&fx1, "hall", &[], &[]).unwrap(), text(&hall("people = \"full\""), "hall", &[], &[]).unwrap()] {
        assert!(now.iter().all(|n| t.contains(&format!("({})", n.id))) && !gone.iter().any(|n| t.contains(&format!("({})", n.id))), "{t}");
    }
    let t = text(&fx1, "hall", &[], &[]).unwrap();
    assert!(card(&t).contains(&format!("{} people are in this room", now.len())) && card(&t).contains("lists everybody in this workspace"), "{t}");
    // asked for by id, the texts of somebody who left are for reading
    let left = "(0004; status: left). Their texts are only for reading: do not answer as them.";
    let t = text(&fx1, "hall", &["0004"], &[]).unwrap();
    assert!(t.contains("# Dee Park") && card(&t).contains(left) && card(&t).contains("not chosen yet"), "{t}");
    let t = text(&fx1, "hall", &["0001", "0004"], &[]).unwrap();
    let speakers = card(&t).lines().find(|l| l.starts_with("- Speakers: ")).unwrap();
    assert!(speakers.contains("(0001), as asked for") && !speakers.contains("0004") && card(&t).contains(left), "{t}");
}

#[test]
fn a_bundle_that_shows_a_person_is_no_room() {
    let fx = fx(|c| c + "\n[[bundles]]\nname = \"person\"\ntarget = \"person\"\n[[bundles.cases]]\nself_member = true\ndocs = [\"PROFILE.md\"]\n");
    let t = tools::bundle(&fx.ws, "person", "0001", &[], &[]).unwrap();
    assert!(t.contains("Voice: short and direct.") && !t.contains("Room card"), "{t}");
}

/// Only a room whose document lets everyone answer has the sentence about that.
#[test]
fn a_card_says_what_to_do_when_everyone_is_asked() {
    use seogo::{everyone::MARK, speaker::Ask};
    let ask = |fx: &Fx, ids: &[&str], have: &[&str], message: Option<&str>| {
        let own = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let (people, have) = (own(ids), own(have));
        let req = bundle::Request { name: "session", target: "01", people: &people, have: &have, ..Default::default() };
        card(&tools::bundle_chosen(&fx.ws, &req, &Ask { message, pick: None }).unwrap().text).to_string()
    };
    // the code of the room is another one with another document
    let code = |t: &str| t[t.find("room:").unwrap()..][..13].to_string();
    let plain = fx(|c| c);
    let marked = fx(|c| c);
    marked.write("rooms/01-dev.md", &format!("{}\n- Who answers: as asked {MARK}\n", marked.read("rooms/01-dev.md")));
    let marked = reopen(marked);
    for (ids, have, message) in [
        (&[][..], &[][..], None),
        (&["0001"], &[], None),
        (&["0001", "0002"], &[], None),
        (&[], &[], Some("Ada Lovelace, look.")),
        (&[], &[], Some("How is the weather?")),
        (&["0002"], &["0001"], None),
    ] {
        let (old, new) = (ask(&plain, ids, have, message), ask(&marked, ids, have, message));
        let next = new.lines().find(|l| l.starts_with("- Next: ")).unwrap();
        let more = if have.is_empty() {
            let have = next[next.rfind("have=").unwrap()..].split_once(')').unwrap().0;
            assert!(have.starts_with("have=[\"room:"), "{new}");
            format!(
                " When a later message asks everyone, call context_bundle(name=\"session\", id=\"01\", for=\"<that message>\", {have}) first: seogo says who answers."
            )
        } else {
            " When the message asks everyone, those who have answered before answer again too.".to_string()
        };
        assert!(next.ends_with(&more), "{new}");
        let new = new.replacen(&more, "", 1);
        assert!(!new.contains("asks everyone"), "{new}");
        if old.contains("room:") {
            assert_eq!(new.replace(&code(&new), &code(&old)), old);
        } else {
            assert_eq!(new, old);
        }
    }
    let q = Some("What does everyone think?");
    assert!(ask(&marked, &[], &[], q).contains("for the message asks everyone") && !ask(&plain, &[], &[], q).contains("everyone"));
}

/// The card says what the tools may write, so that nobody takes a sentence of a bot's own
/// instructions ("I start by reading") for the state of the folder.
#[test]
fn the_card_says_what_may_be_written() {
    common::isolate_state();
    let some = |s: &str| Some(s.to_string());
    for (access, says) in
        [("full", "Writing is on in this folder"), ("memory", "Writing is on for memories only"), ("read-only", "Writing is off in this folder")]
    {
        let d = tempfile::tempdir().unwrap();
        let o = seogo::server::InitOptions {
            preset: some("personas"),
            starter: some("all"),
            lang: some("en"),
            access: some(access),
            personal: some("unknown"),
            port: some("47999"),
            ..Default::default()
        };
        seogo::server::init_options(d.path(), &o, &mut std::io::empty(), &mut Vec::new()).unwrap();
        let ws = Workspace::open(d.path(), None).unwrap();
        let text = |have: &[String]| tools::bundle_with(&ws, &bundle::Request { name: "session", target: "01", have, ..Default::default() }).unwrap();
        let t = text(&[]);
        assert!(card(&t).contains(says) && t.matches("Writing is o").count() == 1, "{access}: {t}");
        // whether to ask first is no matter of the folder
        assert_eq!(t.contains("Whether to ask first is up to the rules and your own instructions"), access == "full", "{t}");
        // a conversation that has the room is not told again
        let room = format!("room:{}", &t.split_once("room:").expect("the name of the room for have").1[..8]);
        let again = text(&[room]);
        assert!(again.contains("Speaker card") && !again.contains("Writing is o"), "{again}");
        // a role that may only read
        let cfg = std::fs::read_to_string(d.path().join("seogo.toml")).unwrap();
        let role = cfg.lines().find(|l| l.starts_with("default_role")).unwrap().to_string();
        std::fs::write(d.path().join("seogo.toml"), cfg.replace(&role, "default_role = \"reader\"")).unwrap();
        let ws = Workspace::open(d.path(), None).unwrap();
        let t = tools::bundle_with(&ws, &bundle::Request { name: "session", target: "01", ..Default::default() }).unwrap();
        assert!(t.contains("Writing is off in this folder"), "{access}: {t}");
    }
}

/// The card does not know who asks: what depends on a token, or on what is written, is not said.
#[test]
fn the_card_says_nothing_about_writing_that_is_not_certain() {
    common::isolate_state();
    let some = |s: &str| Some(s.to_string());
    let card_of = |rooms: Option<&str>, access: &str, edit: &dyn Fn(String) -> String| {
        let d = tempfile::tempdir().unwrap();
        let o = seogo::server::InitOptions {
            preset: some("personas"),
            starter: some("all"),
            lang: some("en"),
            access: some(access),
            personal: some("unknown"),
            port: some("47999"),
            rooms: rooms.map(String::from),
            ..Default::default()
        };
        seogo::server::init_options(d.path(), &o, &mut std::io::empty(), &mut Vec::new()).unwrap();
        let path = d.path().join("seogo.toml");
        std::fs::write(&path, edit(std::fs::read_to_string(&path).unwrap())).unwrap();
        let ws = Workspace::open(d.path(), None).unwrap();
        let t = tools::bundle_with(&ws, &bundle::Request { name: "session", target: "01", ..Default::default() }).unwrap();
        assert!(t.contains("Room card"), "{t}");
        t
    };
    let same = |c: String| c;
    // rooms with a token: who has none can write nothing in them
    let t = card_of(Some("HR"), "full", &same);
    assert!(!t.contains("Writing is o"), "{t}");
    // a default role for a part of the files
    let part = |role: &'static str| {
        move |c: String| {
            let was = c.lines().find(|l| l.starts_with("default_role")).unwrap().to_string();
            c.replace(&was, "default_role = \"part\"") + "\n[[permissions.roles]]\nname = \"part\"\n" + role + "\n"
        }
    };
    for role in [r#"groups = ["read", "memory", "wiki"]"#, r#"groups = ["read", "resource"]"#, "groups = [\"read\", \"persona\"]\ntypes = [\"person\"]"] {
        let t = card_of(None, "full", &part(role));
        assert!(!t.contains("Writing is o"), "{role}: {t}");
    }
    // the same way of editing, with roles that are certain
    let t = card_of(None, "full", &part(r#"groups = ["read", "memory"]"#));
    assert!(t.contains("Writing is on for memories only"), "{t}");
    let t = card_of(None, "full", &part(r#"groups = ["read", "persona"]"#));
    assert!(t.contains("Writing is on in this folder"), "{t}");
}
