//! `workspace_guide` and `seogo guide`: the steps of a setup in a conversation.
mod common;

use seogo::guide::{self, guide, next};
use std::collections::BTreeSet;

/// What the first adapter says about work on other computers.
fn computers(l: &str) -> &'static str {
    seogo::connect::adapters()[0].computers(l).0
}

fn en(fx: &common::Fx, topic: Option<&str>) -> String {
    guide(&fx.ws, topic, Some("en")).unwrap()
}

fn en_of(ws: &seogo::store::Workspace, topic: &str) -> String {
    guide(ws, Some(topic), Some("en")).unwrap()
}

/// The `{names}` of each part of a text.
fn placeholders(text: &str) -> Vec<BTreeSet<String>> {
    let re = regex::Regex::new(r"\{([a-z]+)\}").unwrap();
    text.replace("\r\n", "\n").split("<!-- ").skip(1).map(|p| re.captures_iter(p).map(|c| c[1].to_string()).collect()).collect()
}

#[test]
fn every_language_has_the_same_parts() {
    assert_eq!(guide::languages().collect::<Vec<_>>(), seogo::summary::text::languages().collect::<Vec<_>>());
    let en = guide::parts("en");
    for t in guide::TOPICS {
        assert!(en.contains(t), "no text for {t}");
    }
    let ends = |text: &str| text.lines().filter(|l| l.starts_with("<!-- ")).map(str::to_string).collect::<Vec<_>>();
    assert_eq!(
        ends(computers("en"))[..10],
        [
            "<!-- offer -->",
            "<!-- look -->",
            "<!-- rules -->",
            "<!-- connect -->",
            "<!-- work -->",
            "<!-- see -->",
            "<!-- helper -->",
            "<!-- person -->",
            "<!-- back -->",
            "<!-- role -->"
        ]
    );
    assert_eq!(ends(computers("en")), ends(computers("ko")));
    assert_eq!(placeholders(computers("en")), placeholders(computers("ko")));
    assert_eq!(en, guide::parts("ko"));
    assert_eq!(placeholders(include_str!("../locales/guide.en.md")), placeholders(include_str!("../locales/guide.ko.md")));
    // whatever else stands in braces would be taken out of the text without a word
    let odd = regex::Regex::new(r"\{[^a-z}][^}]*\}|\{[a-z]*[^a-z}][^}]*\}").unwrap();
    for text in [include_str!("../locales/guide.en.md"), include_str!("../locales/guide.ko.md"), computers("en"), computers("ko")] {
        assert!(odd.find(text).is_none(), "{:?}", odd.find(text));
    }
}

#[test]
fn one_thing_comes_next() {
    assert_eq!(next(true, true, false, Some(0), Some(0), false), Some("check"));
    assert_eq!(next(false, true, false, Some(0), Some(0), false), Some("connect"));
    // then what a room still offers, whoever is there already
    assert_eq!(next(false, true, true, Some(1), Some(1), false), Some("connect"));
    assert_eq!(next(false, false, true, Some(3), Some(1), true), Some("interview"));
    // the one person is the one seogo came with
    assert_eq!(next(false, false, false, Some(1), Some(1), false), Some("person"));
    assert_eq!(next(false, false, false, Some(2), Some(0), false), Some("room"));
    assert_eq!(next(false, false, false, Some(2), Some(1), false), Some("nightly"));
    assert_eq!(next(false, false, false, Some(2), Some(1), true), None);
    // a workspace of notes has neither people nor rooms
    assert_eq!(next(false, false, false, None, None, true), None);
}

#[test]
fn the_overview_says_what_is_there_and_what_comes_next() {
    let fx = common::fixture();
    let text = en(&fx, None);
    // who left does not count
    assert!(text.contains("- Check: no errors\n- People: 3\n"), "{text}");
    assert!(text.contains("there is no `.seogo/setup.toml`") && text.contains("topic `nightly`"), "{text}");
    assert!(!text.contains("<!--"), "{text}");
    // this PC has no token yet
    fx.write(".seogo/setup.toml", "schema_version = 1\n");
    assert!(en(&fx, None).contains("topic `connect`"));
    seogo::setup::setup(&fx.ws, true).unwrap();
    let text = en(&fx, None);
    assert!(text.contains("- This computer: set up\n") && text.contains("topic `nightly`"), "{text}");
    fx.write(".seogo/setup.toml", "schema_version = 1\n[schedule]\ncommit_at = \"23:30\"\n");
    assert!(en(&fx, None).contains("Nothing is missing."));
    // an error comes before everything else
    let broken = fx.read("people.jsonl") + "{\"date\": \"2026-01-04\", \"op\": \"hire\", \"id\": \"0009\"\n";
    fx.write("people.jsonl", &broken);
    let text = en(&fx, None);
    assert!(text.contains("topic `check`") && text.contains("people.jsonl"), "{text}");
}

/// A setup.toml that cannot be read is an error to correct, not the end of the help.
#[test]
fn the_overview_survives_a_broken_setup_file() {
    let fx = common::fixture();
    fx.write(".seogo/setup.toml", "schema_version = \n");
    let text = en(&fx, None);
    assert!(text.contains("setup.toml") && text.contains("topic `check`") && text.contains("- People: not known"), "{text}");
}

/// Another job that runs `seogo commit`: the daily commit is not suggested again.
#[test]
fn a_daily_commit_by_another_job_counts() {
    let fx = common::fixture();
    let run = |id: u32, days: i64| {
        let time = seogo::util::rfc3339_days_ago(days);
        format!("{{\"id\":\"{id}\",\"time\":\"{time}\",\"cmd\":\"commit\",\"state\":\"start\"}}\n")
    };
    fx.write(".seogo/local/runs.jsonl", &(run(1, 40) + &run(2, 1)));
    assert!(en(&fx, None).contains("topic `nightly`"), "one day is no habit");
    fx.write(".seogo/local/runs.jsonl", &(run(1, 2) + &run(2, 1)));
    assert!(en(&fx, None).contains("Nothing is missing."));
}

/// `[persona] enabled = false` stops agents from answering as people; the people are still there.
#[test]
fn people_can_be_added_when_agents_do_not_answer_as_them() {
    let fx = common::fixture();
    let on = en(&fx, Some("person"));
    fx.write("seogo.toml", &(fx.read("seogo.toml") + "\n[persona]\nenabled = false\n"));
    let ws = seogo::store::Workspace::open(fx.root(), None).unwrap();
    let fx = common::Fx { ws, ..fx };
    assert_eq!(en(&fx, Some("person")), on);
    assert!(en(&fx, None).contains("- People: 3\n") && en(&fx, Some("room")).contains("`rooms/*.md`"));
}

/// The commands and options that the texts name are there.
#[test]
fn the_texts_name_commands_that_exist() {
    let seogo = |args: &[&str]| {
        let o = common::seogo().args(args).output().unwrap();
        (o.status.success(), String::from_utf8_lossy(&o.stdout).to_string())
    };
    let code = regex::Regex::new("`seogo ((?:pack|newface) [a-z]+|[a-z]+)([^`]*)`").unwrap();
    let option = regex::Regex::new("--[a-z][a-z-]*").unwrap();
    let mut seen = BTreeSet::new();
    for text in [include_str!("../locales/guide.en.md"), include_str!("../locales/guide.ko.md")] {
        for c in code.captures_iter(text) {
            seen.insert((c[1].to_string(), option.find_iter(&c[2]).map(|o| o.as_str().to_string()).collect::<Vec<_>>()));
        }
    }
    assert!(seen.len() > 5, "{seen:?}");
    for (command, options) in seen {
        let (ok, help) = seogo(&command.split(' ').chain(["--help"]).collect::<Vec<_>>());
        assert!(ok, "no command {command}");
        for o in options {
            assert!(help.contains(&o), "seogo {command} has no {o}");
        }
    }
}

#[test]
fn a_topic_names_the_fields_and_files_of_this_workspace() {
    let fx = common::fixture();
    let person = en(&fx, Some("person"));
    assert!(person.contains("`type=\"person\"`") && person.contains("`team`, `lead`, `tag`, `name`, `slug`"), "{person}");
    // a folder that keeps its rooms in files: how is seen there
    assert!(en(&fx, Some("rules")).contains("no list of their own") && en(&fx, Some("keeper")).contains("Nobody is chosen"));
    let personal = en(&fx, Some("personal"));
    assert!(personal.contains("no such rule yet") && personal.contains("AGENTS.md") && personal.contains("## Personal details"), "{personal}");
    assert!(person.contains("`PROFILE.md`, `NOTES.md`") && !person.contains("The tools cannot"), "{person}");
    // rooms are plain files here: the tools cannot add one
    let room = en(&fx, Some("room"));
    assert!(room.contains("The tools cannot create a `room` here") && room.contains("`rooms/*.md`"), "{room}");
    // the same when writing is off
    let cfg =
        fx.read("seogo.toml").replace("[write]\nenabled = true", "[write]\nenabled = false").replace("[write]\r\nenabled = true", "[write]\nenabled = false");
    fx.write("seogo.toml", &cfg);
    let ws = seogo::store::Workspace::open(fx.root(), None).unwrap();
    assert!(guide(&ws, Some("person"), Some("en")).unwrap().contains("The tools cannot create a `person` here"));
    assert!(guide(&fx.ws, Some("nothing"), None).unwrap_err().contains("other-pc"));
}

/// The topics about daily use name the paths, fields and rules of the folder that `seogo init` makes.
#[test]
fn the_topics_fit_a_new_folder() {
    common::isolate_state();
    let d = tempfile::tempdir().unwrap();
    let some = |s: &str| Some(s.to_string());
    let o = seogo::server::InitOptions { preset: some("personas"), starter: some("one"), access: some("full"), port: some("47999"), ..Default::default() };
    for lang in guide::languages() {
        let root = d.path().join(lang);
        std::fs::create_dir(&root).unwrap();
        let o = seogo::server::InitOptions { lang: some(lang), ..o.clone() };
        seogo::server::init_options(&root, &o, &mut std::io::empty(), &mut Vec::new()).unwrap();
        let ws = seogo::store::Workspace::open(&root, None).unwrap();
        let name = seogo::starter::Starter::new(lang).unwrap().name().to_string();
        for (topic, parts) in [
            ("where", vec!["`people.jsonl`, `people/[0-9]*-*`", "`rules/*`", "`memories`", "`seogo.toml`"]),
            ("members", vec!["`rooms`", "`lists`", "`first`"]),
            ("rules", vec!["`common`", "`records`, `talk`, `work`", "`RULE.md`", "`rules`"]),
            ("memory", vec!["`memory_add`", "docs/config.md#a-world"]),
            (
                "interview",
                vec![
                    r#"`node_get(type="memory", filter={"owner": ["world", "user"], "status": "active"}, docs=["text"])`"#,
                    "`request_id`",
                    "`node_update`",
                    "`invent`",
                    "`ROOM.md`",
                    "\n5. **",
                ],
            ),
            ("world", vec!["`node_update`", "`RULE.md`", "(id=\"world\"", "id=\"user\"", "\n5. **"]),
            ("personal", vec!["`personal`", "`invent`", "`ask`", "`unknown`", "tag=\"personal\"", "`RULE.md`", "\n## "]),
            ("care", vec!["`push_plan`"]),
            ("panel", vec!["`seogo setup --panel \"<", "`next`", "`seogo panel settings`", "`seogo setup --panel none`"]),
            ("connect", vec!["`panel`"]),
            ("keeper", vec![name.as_str(), "`workspace_keeper`"]),
            ("care", vec![env!("CARGO_PKG_VERSION")]),
            ("person", vec!["`node_suspend`", "`seogo pack import "]),
            ("pack", vec!["`seogo pack import <", "`seogo pack export --people ", "`seogo backup --private`", "`seogo restore <", "--confirm <", "`look_at`"]),
        ] {
            let text = guide(&ws, Some(topic), Some(lang)).unwrap();
            for part in parts {
                assert!(text.contains(part), "{lang} {topic} {part}: {text}");
            }
        }
        assert!(guide(&ws, None, Some(lang)).unwrap().contains(&format!("{name} (0001)")));
        // who is there already is named, so nobody is suggested a second time
        let text = guide(&ws, Some("interview"), Some(lang)).unwrap();
        assert!(text.split_once("; room ").is_some_and(|(before, _)| before.ends_with(&name)), "{lang}: {text}");
    }
}

/// A folder where the tools may not write, and one where each write needs the
/// token of a room: no topic sends an agent to a call that would be refused.
#[test]
fn the_topics_fit_what_may_be_written() {
    common::isolate_state();
    let d = tempfile::tempdir().unwrap();
    let some = |s: &str| Some(s.to_string());
    for lang in guide::languages() {
        for (access, rooms) in [("read-only", None), ("memory", None), ("full", some("HR")), ("full", None)] {
            let root = d.path().join(format!("{lang}-{access}-{}", rooms.is_some()));
            std::fs::create_dir(&root).unwrap();
            let o = seogo::server::InitOptions {
                preset: some("personas"),
                starter: some("one"),
                lang: some(lang),
                access: some(access),
                rooms: rooms.clone(),
                port: some("47999"),
                ..Default::default()
            };
            seogo::server::init_options(&root, &o, &mut std::io::empty(), &mut Vec::new()).unwrap();
            let ws = seogo::store::Workspace::open(&root, None).unwrap();
            let text = |topic: &str| guide(&ws, Some(topic), Some(lang)).unwrap();
            for topic in ["person", "room", "members", "rules", "keeper", "memory", "personal", "interview", "world"] {
                let (text, what) = (text(topic), format!("{lang} {access} {rooms:?} {topic}"));
                let memory = matches!(topic, "memory" | "personal" | "interview" | "world");
                for tool in ["`node_update`", "`node_suspend`", "`node_end`", "`node_restore`"] {
                    assert!(access == "full" || !text.contains(tool), "{what} {tool}: {text}");
                }
                assert!(access != "read-only" || !text.contains("`memory_") && !text.contains("memory_add("), "{what}: {text}");
                assert_eq!(text.contains("`room_token`"), rooms.is_some(), "{what}: {text}");
                assert!(!memory || access == "read-only" || text.contains("memory_add"), "{what}: {text}");
                if topic == "interview" && access == "memory" {
                    // only what becomes a memory is asked and written
                    assert!(
                        text.contains("\n2. ") && !text.contains("`invent`") && !text.contains("node_create") && !text.contains("`ROOM.md`"),
                        "{what}: {text}"
                    );
                    assert!(text.contains("`rules/*`") && text.contains("memory_forget"), "{what}: {text}");
                }
                assert!(!text.contains('{') || memory, "{what}: a place that was not filled in: {text}");
            }
            // rights and tokens go by the name of a room
            assert_eq!(text("room").contains("`[[permissions.rooms]]`"), rooms.is_some(), "{}", text("room"));
            if access == "read-only" {
                for (topic, part) in
                    [("person", "`leave`"), ("person", "`people.jsonl`"), ("room", "`close`"), ("rules", "`rooms.jsonl`"), ("rules", "`rules/*`")]
                {
                    assert!(text(topic).contains(part), "{lang} {topic} {part}: {}", text(topic));
                }
                // the way back, and the time that puts a line after those of the same day
                for (topic, part) in [("person", "`resume`"), ("person", "`return`"), ("person", "`recorded`"), ("room", "`reopen`"), ("room", "`recorded`")] {
                    assert!(text(topic).contains(part), "{lang} {topic} {part}: {}", text(topic));
                }
                assert!(!text("personal").contains("`invent`:") && text("personal").contains("`unknown`:"));
            }
        }
    }
}

/// Where rules are sections of a file, a new one is found only by an id in its heading.
#[test]
fn a_rule_that_is_a_section_gets_an_id() {
    common::isolate_state();
    let d = tempfile::tempdir().unwrap();
    let kept = include_str!("../examples/team/RULES.md");
    std::fs::write(d.path().join("seogo.toml"), include_str!("../examples/team/seogo.toml")).unwrap();
    std::fs::write(d.path().join("RULES.md"), kept).unwrap();
    std::fs::write(d.path().join("people.jsonl"), include_str!("../examples/team/people.jsonl")).unwrap();
    std::fs::write(d.path().join("resources.jsonl"), "").unwrap();
    let ws = seogo::store::Workspace::open(d.path(), None).unwrap();
    for lang in guide::languages() {
        let text = |topic: &str| guide(&ws, Some(topic), Some(lang)).unwrap();
        assert!(text("personal").contains("`{#personal}`"), "{}", text("personal"));
        assert!(text("rules").contains("`{#<id>}`"), "{}", text("rules"));
    }
    std::fs::write(d.path().join("RULES.md"), format!("{kept}\n## Personal details {{#personal}}\n\nAsk.\n")).unwrap();
    let ws = seogo::store::Workspace::open(d.path(), None).unwrap();
    assert!(!en_of(&ws, "personal").contains("no such rule yet"), "{}", en_of(&ws, "personal"));
}

/// A folder that was there before: the samples are shown, and where a world
/// has no place yet the topics send to the document and not to a tool.
#[test]
fn a_folder_without_a_world_gets_the_samples() {
    let fx = common::fixture();
    for topic in ["world", "interview"] {
        let text = en(&fx, Some(topic));
        for w in seogo::starter::worlds("en").unwrap() {
            assert!(text.contains(&w.name) && w.people.iter().all(|p| text.contains(&p.name)), "{topic} {}: {text}", w.id);
        }
        assert!(text.contains("docs/config.md#a-world") && !text.contains("(id=\"world\""), "{topic}: {text}");
    }
}

/// The world and the user have the names that the folder gave them: the rule says which ones.
#[test]
fn a_world_with_another_name() {
    common::isolate_state();
    let d = tempfile::tempdir().unwrap();
    let other = |text: &str| {
        let text = text.replace("{#world}", "{#village}").replace(r#"["world", "user"]"#, r#"["reedwater", "guest"]"#);
        text.replace(r#"id="world" or "user""#, r#"id="reedwater" or "guest""#).replace("(world: ", "(reedwater: ")
    };
    let cfg = include_str!("../examples/team/seogo.toml").replace("name = \"world\"", "name = \"setting\"");
    let cfg = cfg.replace("{ id = \"world\"", "{ id = \"reedwater\"").replace("{ id = \"user\"", "{ id = \"guest\"").replace("\"world\"]", "\"setting\"]");
    let cfg = cfg.replace("\"Memory\", \"setting\"]", "\"Memory\", \"village\"]");
    std::fs::write(d.path().join("seogo.toml"), cfg).unwrap();
    std::fs::write(d.path().join("RULES.md"), other(include_str!("../examples/team/RULES.md"))).unwrap();
    std::fs::write(d.path().join("people.jsonl"), include_str!("../examples/team/people.jsonl")).unwrap();
    std::fs::write(d.path().join("resources.jsonl"), "").unwrap();
    let ws = seogo::store::Workspace::open(d.path(), None).unwrap();
    for lang in guide::languages() {
        let text = |topic: &str| guide(&ws, Some(topic), Some(lang)).unwrap();
        for topic in ["world", "interview"] {
            let t = text(topic);
            for part in ["(id=\"reedwater\"", "id=\"guest\"", "`village`"] {
                assert!(t.contains(part), "{lang} {topic} {part}: {t}");
            }
            assert!(!t.contains("id=\"world\"") && !t.contains("id=\"user\"") && !t.contains("docs/config.md#a-world"), "{lang} {topic}: {t}");
        }
        assert!(text("interview").contains(r#"{"owner": ["reedwater", "guest"], "status": "active"}"#), "{}", text("interview"));
    }
}

/// The help is the same whoever keeps the folder: no text knows the first person.
#[test]
fn no_text_names_the_first_person() {
    for lang in guide::languages() {
        let name = seogo::starter::Starter::new(lang).unwrap().name().to_string();
        for text in [include_str!("../locales/guide.en.md"), include_str!("../locales/guide.ko.md"), seogo::agents::TEMPLATE] {
            assert!(!text.contains(&name), "{name}");
        }
    }
}

/// This one is read again at each step, so it is short. It sets nothing up, asks for a last yes itself, and the
/// commands it names write nothing into the folder before that.
const STEPS_OF_ITS_OWN: &str = "newface";

/// The rules that keep a setup in a chat safe are in every text.
#[test]
fn every_text_begins_with_the_rules() {
    let fx = common::fixture();
    for lang in guide::languages() {
        for topic in guide::TOPICS.iter().filter(|t| **t != STEPS_OF_ITS_OWN).map(|t| Some(*t)).chain([None]) {
            let text = guide(&fx.ws, topic, Some(lang)).unwrap();
            for part in ["`seogo token`", "`seogo setup --apply --plan <", "`--yes`"] {
                assert!(text.contains(part), "{lang} {topic:?} {part}: {text}");
            }
        }
    }
}

/// A folder of `seogo init` and a second person, with some pictures that wait.
fn with_pictures(root: &std::path::Path, lang: &str) -> seogo::store::Workspace {
    let some = |s: &str| Some(s.to_string());
    let o = seogo::server::InitOptions {
        preset: some("personas"),
        starter: some("one"),
        lang: some(lang),
        access: some("full"),
        port: some("47999"),
        ..Default::default()
    };
    seogo::server::init_options(root, &o, &mut std::io::empty(), &mut Vec::new()).unwrap();
    let log = root.join("people.jsonl");
    let join = "{\"date\": \"2026-01-02\", \"op\": \"join\", \"id\": \"0002\", \"folder\": \"0002-mira\", \"name\": \"Mira\", \"role\": \"baker\", \"rooms\": [\"01\"]}\n";
    std::fs::write(&log, std::fs::read_to_string(&log).unwrap() + join).unwrap();
    std::fs::create_dir_all(root.join("people/0002-mira")).unwrap();
    for doc in ["PROFILE.md", "NOTES.md"] {
        std::fs::write(root.join("people/0002-mira").join(doc), "# Mira\n").unwrap();
    }
    std::fs::create_dir_all(root.join("photos/mira")).unwrap();
    for n in 1..=14 {
        std::fs::write(root.join(format!("photos/mira/{n:02}.png")), format!("picture {n}")).unwrap();
    }
    seogo::store::Workspace::open(root, None).unwrap()
}

fn git(root: &std::path::Path, args: &[&str]) {
    assert!(std::process::Command::new("git").arg("-C").arg(root).args(args).status().unwrap().success());
}

/// Each step is read from the folder: nothing else remembers how far it got.
#[test]
fn pictures_go_on_where_the_folder_is() {
    use seogo::write::{self, Opts, RegisterArgs};
    common::isolate_state();
    let d = tempfile::tempdir().unwrap();
    let ws = with_pictures(d.path(), "en");
    let text = || guide(&ws, Some("photos"), Some("en")).unwrap();
    let next = || text().split("**Next:** ").nth(1).unwrap().lines().next().unwrap().to_string();
    let c = common::hr();
    let o = |tool| Opts { caller: &c, tool, dry_run: false, confirm: None, date: None };
    let add = |kind: &str, source: Option<&str>, path: Option<&str>| {
        let a = RegisterArgs { owner: "0002", kind, path, source, description: "" };
        write::resource_register(&ws, &a, &o("resource_register")).unwrap()
    };
    // the first person came with a portrait
    let now = text();
    assert!(now.contains("- Portrait: 1 of 2 people have one. Without: [baker] Mira (0002)\n"), "{now}");
    assert!(now.contains("- Not registered yet: `photos/mira`: 14 files, 131 B (01.png, 02.png,") && now.contains("12.png and 2 more)"), "{now}");
    assert_eq!(next(), "the portrait of [baker] Mira (0002).");
    // (only the pattern for the previews has places of its own)
    assert!(now.contains("in no git repository") && !now.replace("{dir}/thumbs/{stem}.webp", "").contains('{'), "{now}");
    add("portrait", Some("photos/mira/03.png"), None);
    assert!(text().contains("- Portrait: everybody has one\n"));
    assert_eq!(next(), "the extra photos that are not registered yet.");

    // in git: asked before the first one, until the answer is in the settings
    git(d.path(), &["init", "-q"]);
    assert!(text().contains("Before the first ones ask once") && text().contains("path = \"photos/**\""), "{}", text());
    let settings = std::fs::read_to_string(d.path().join("seogo.toml")).unwrap();
    let with = |answer: &str| {
        std::fs::write(d.path().join("seogo.toml"), settings.replace("fields = [\"scene\"] }", &format!("fields = [\"scene\"], local_only = {answer} }}")))
            .unwrap();
    };
    with("false");
    assert!(text().contains("The next `seogo commit` takes them") && !text().contains("git add") && !text().contains("ask once"), "{}", text());
    with("true");
    assert!(text().contains("They stay out of git") && !text().contains("ask once"));
    add("photo", None, Some("photos/mira/01.png"));
    assert!(next().starts_with("git treats files otherwise") && text().contains("- Git: 1 file(s) with local_only = true are not excluded"), "{}", text());
    // the rule is there: the user runs a command some time, and the next step comes
    let setup = d.path().join(".seogo/setup.toml");
    let before = std::fs::read_to_string(&setup).unwrap();
    std::fs::write(&setup, before.clone() + "\n[[resources.tracking]]\npath = \"photos/**\"\nstore = \"exclude\"\n").unwrap();
    assert!(!next().starts_with("git treats") && text().contains("- Git: the rule that keeps 1 files out is in"), "{}", text());
    std::fs::write(&setup, before).unwrap();
    std::fs::write(d.path().join(".gitignore"), "/.seogo/local/\n/photos/**\n").unwrap();
    assert!(next().starts_with("references of") && text().contains("- Extra photos: 1, of 1 people\n"), "{}", text());

    // a file that is not on this PC, and writing that is off
    std::fs::remove_file(d.path().join("photos/mira/01.png")).unwrap();
    assert!(text().contains("- Registered, but not on this computer: photos/mira/01.png\n"), "{}", text());
    std::fs::write(d.path().join("seogo.toml"), settings.replace("[write]\nenabled = true", "[write]\nenabled = false")).unwrap();
    assert!(next().starts_with("writing is off here"), "{}", text());
}

/// A folder that has no place for the pictures gets the settings, and only those that it lacks.
#[test]
fn pictures_begin_with_the_settings() {
    let fx = common::fixture();
    let text = en(&fx, Some("photos"));
    let toml = |text: &str| text.split("```").nth(1).unwrap().trim_start_matches("toml").to_string();
    for kind in ["portrait", "reference", "photo"] {
        assert!(toml(&text).contains(&format!("name = \"{kind}\"")), "{kind}: {text}");
    }
    // the same as in a folder that `seogo init` makes
    let kinds = |text: &str| -> Vec<toml::Value> { toml::from_str::<toml::Value>(text).unwrap()["kinds"].as_array().unwrap().clone() };
    let init = include_str!("../locales/init/personas.toml").replace("\r\n", "\n");
    let from = init.find("[resources]").unwrap() + init[init.find("[resources]").unwrap()..].find("kinds = [").unwrap();
    let init = &init[from..from + init[from..].find("\n]").unwrap() + 2];
    assert_eq!(kinds(&format!("kinds = [{}]", toml(&text))), kinds(init));
    assert!(text.contains("min_seogo") && text.contains("use = \"reference\""), "{text}");
    // what it names works as it is
    let entries = toml(&text);
    fx.write("seogo.toml", &fx.read("seogo.toml").replacen("kinds = [\n", &format!("kinds = [\n{entries}"), 1));
    let ws = seogo::store::Workspace::open(fx.root(), None).unwrap();
    assert_eq!(seogo::tools::check(&ws).unwrap()["errors"], serde_json::json!([]));
    let text = guide(&ws, Some("photos"), Some("en")).unwrap();
    assert!(text.contains("**Next:** the portrait of") && !text.contains("```"), "{text}");
}

/// Rules and folders come from where the pictures really are, and no rule takes
/// the folder of a person or anything that is no picture.
#[test]
fn pictures_are_looked_for_where_they_are() {
    use seogo::write::{self, Opts, RegisterArgs};
    common::isolate_state();
    let c = common::hr();
    // (registered of Mira, others, rules, where to look, where to put them)
    // (a "+" before one of the others: it is registered too)
    type Case = (&'static str, &'static [&'static str], &'static str, &'static [&'static str], &'static str);
    let cases: [Case; 9] = [
        ("photos/mira/a.png", &["photos/teo/b.png"], "`path = \"photos/**\"`,", &["`photos/teo`: 1 files"], "`photos/<name>/`"),
        (
            "photos/mira/a.png",
            &["+photos/mira/2024/c.png", "+people/0002-mira/photos/d.png", "people/0003-teo/photos/b.png"],
            "`path = \"people/*/photos/**\"`, `path = \"photos/**\"`,",
            &["`people/0003-teo/photos`: 1 files"],
            "`photos/<name>/`",
        ),
        ("photos/mira/2024/a.png", &["photos/teo/b.png"], "`path = \"photos/**\"`,", &["`photos/teo`: 1 files"], "`photos/<name>/`"),
        (
            "people/0002-mira/photos/a.png",
            &["people/0003-teo/photos/b.png"],
            "`path = \"people/*/photos/**\"`,",
            &["`people/0003-teo/photos`: 1 files"],
            "`people/<folder of the person>/photos/`",
        ),
        ("people/0002-mira/a.png", &[], "`kind = \"photo\"`,", &[], "`photos/<name>/`"),
        ("media/mira/a.png", &["media/teo/b.png", "media/plan.md"], "`path = \"media/mira/**\"`,", &["`media/teo`: 1 files"], "`media/<name>/`"),
        ("media/mira/a.png", &["media/mira/plan.md"], "`kind = \"photo\"`,", &[], "`media/<name>/`"),
        ("people/0002-mira/notes/a.png", &["people/0003-teo/notes/plan.md"], "`kind = \"photo\"`,", &[], "`people/<folder of the person>/notes/`"),
        ("all/a.png", &["all/b.png"], "`path = \"all/**\"`,", &["`all`: 1 files"], "`all/<name>/`"),
    ];
    for (file, others, rules, look, put) in cases {
        let d = tempfile::tempdir().unwrap();
        let ws = with_pictures(d.path(), "en");
        std::fs::remove_dir_all(d.path().join("photos")).unwrap();
        let log = d.path().join("people.jsonl");
        let join = "{\"date\": \"2026-01-02\", \"op\": \"join\", \"id\": \"0003\", \"folder\": \"0003-teo\", \"name\": \"Teo\", \"role\": \"baker\", \"rooms\": [\"01\"]}\n";
        std::fs::write(&log, std::fs::read_to_string(&log).unwrap() + join).unwrap();
        for f in ["people/0003-teo/PROFILE.md", "people/0003-teo/NOTES.md", file].iter().chain(others) {
            let p = d.path().join(f.trim_start_matches('+'));
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, format!("# {f}\n")).unwrap();
        }
        ws.invalidate();
        git(d.path(), &["init", "-q"]);
        for file in others.iter().filter_map(|f| f.strip_prefix('+')).chain([file]) {
            let a = RegisterArgs { owner: "0002", kind: "photo", path: Some(file), source: None, description: "" };
            write::resource_register(&ws, &a, &Opts { caller: &c, tool: "resource_register", dry_run: false, confirm: None, date: None }).unwrap();
        }
        let text = guide(&ws, Some("photos"), Some("en")).unwrap();
        assert!(text.contains(&format!("for each of these: {rules} with")), "{file}: {text}");
        assert!(text.contains(put), "{file}: {text}");
        let waits: Vec<&str> = text.lines().filter_map(|l| l.strip_prefix("- Not registered yet: ")).collect();
        assert!(waits.len() == look.len() && waits.iter().zip(look).all(|(w, l)| w.starts_with(l)), "{file}: {waits:?}");
    }
}

/// A copy of a registered picture is no work that is left, and many folders are counted.
#[test]
fn pictures_that_wait_are_counted() {
    common::isolate_state();
    let d = tempfile::tempdir().unwrap();
    let ws = with_pictures(d.path(), "en");
    let c = common::hr();
    let o = seogo::write::Opts { caller: &c, tool: "resource_register", dry_run: false, confirm: None, date: None };
    let waits =
        || guide(&ws, Some("photos"), Some("en")).unwrap().lines().filter(|l| l.starts_with("- Not registered yet")).map(String::from).collect::<Vec<_>>();
    let many = seogo::resources::Many {
        owner: Some("0002"),
        kind: "photo",
        from: seogo::resources::From::Files("photos/mira"),
        description: "",
        fields: &Default::default(),
    };
    seogo::resources::register_many(&ws, &many, &o, seogo::resources::READING).unwrap();
    std::fs::copy(d.path().join("photos/mira/01.png"), d.path().join("photos/mira/copy.png")).unwrap();
    assert_eq!(waits(), [""; 0]);
    for n in 0..7 {
        std::fs::create_dir_all(d.path().join(format!("photos/p{n}"))).unwrap();
        std::fs::write(d.path().join(format!("photos/p{n}/a.png")), "x").unwrap();
    }
    assert!(waits().len() == 6 && waits()[5].ends_with("2 more files in 2 more folders"), "{:?}", waits());
}

/// A registration that is answered and not in the files yet counts, and so does
/// a text that is to come between the pictures: a rule must not take it along.
#[test]
fn pictures_are_the_same_before_and_after_they_are_saved() {
    use seogo::accept_log::{Accept, FileOp};
    use seogo::saver::{PATIENCE, Saver, Settings};
    use seogo::write::{self, Opts, RegisterArgs};
    use serde_json::json;
    common::isolate_state();
    let d = tempfile::tempdir().unwrap();
    drop(with_pictures(d.path(), "en"));
    let cfg = d.path().join("seogo.toml");
    let kept_out = std::fs::read_to_string(&cfg).unwrap().replace("fields = [\"scene\"] }", "fields = [\"scene\"], local_only = true }");
    std::fs::write(&cfg, kept_out).unwrap();
    git(d.path(), &["init", "-q"]);
    std::fs::create_dir_all(d.path().join("inbox")).unwrap();
    std::fs::write(d.path().join("inbox/mira.txt"), "a text waits to be saved\n").unwrap();
    let ws = std::sync::Arc::new(seogo::store::Workspace::open(d.path(), None).unwrap());
    let long = std::time::Duration::from_secs(3600);
    let saver = Saver::start(&ws, Settings { quiet: long, max_delay: long, dir: None }, true).unwrap();
    let c = common::hr();
    let o = Opts { caller: &c, tool: "resource_register", dry_run: false, confirm: None, date: None };
    let add = |kind: &str, source: Option<&str>, path: Option<&str>| {
        let v = write::resource_register(&ws, &RegisterArgs { owner: "0002", kind, path, source, description: "" }, &o).unwrap();
        assert_eq!(v["status"], "accepted", "{v}");
    };
    let see = || {
        let c = seogo::tools::check(&ws).unwrap();
        let of = |k: &str| c[k].as_array().unwrap().iter().map(|w| w.to_string()).filter(|w| w.contains("local_only") || k == "errors").collect::<Vec<_>>();
        (guide(&ws, Some("photos"), Some("en")).unwrap(), of("errors"), of("warnings"))
    };
    add("photo", None, Some("photos/mira/01.png"));
    let (text, errors, warnings) = see();
    assert!(text.contains("- Extra photos: 1, of 1 people\n") && text.contains("`photos/mira`: 13 files"), "{text}");
    assert!(errors.is_empty() && warnings.len() == 1 && warnings[0].contains("path = \\\"photos/**"), "{errors:?} {warnings:?}");

    add("portrait", Some("inbox/mira.txt"), None);
    let files = vec![FileOp::Put { path: "photos/mira/about.md".into(), before: None, after: "# About\n".into() }];
    let w =
        Accept { op: seogo::util::ulid(), at: seogo::util::now_rfc3339(), tool: "test_write".into(), files, answer: json!({"ok": true}), ..Default::default() };
    saver.accept(saver.number(), w).unwrap();
    let before = see();
    assert!(before.0.contains("- Portrait: everybody has one\n") && !before.0.contains("not on this computer"), "{}", before.0);
    assert!(before.1.is_empty() && before.2.len() == 1 && before.2[0].contains("kind = \\\"photo") && !before.2[0].contains("path ="), "{before:?}");
    assert!(!d.path().join("photos/mira/about.md").exists());
    assert_eq!(saver.flush(&ws, PATIENCE)["saved"], 3);
    assert_eq!(see(), before);
}

/// Kinds with names of their own, and one with `single` that is no portrait.
#[test]
fn pictures_have_kinds_of_other_names() {
    common::isolate_state();
    let d = tempfile::tempdir().unwrap();
    with_pictures(d.path(), "en");
    let file = d.path().join("seogo.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    let text = text
        .replace("name = \"portrait\"", "name = \"avatar\", use = \"portrait\"")
        .replace("name = \"reference\"", "name = \"face\", use = \"reference\"")
        .replace("name = \"photo\"", "name = \"pictures\", use = \"photo\"")
        .replacen("kinds = [\n", "kinds = [\n  { name = \"contract\", single = true },\n", 1);
    std::fs::write(&file, &text).unwrap();
    let ws = seogo::store::Workspace::open(d.path(), None).unwrap();
    let text = guide(&ws, Some("photos"), Some("en")).unwrap();
    for kind in ["avatar", "face", "pictures"] {
        assert!(text.contains(&format!("kind=\"{kind}\"")), "{kind}: {text}");
    }
    assert!(!text.contains("contract"), "{text}");
    // without any `use` a kind with `single` is the one for portraits
    let plain = std::fs::read_to_string(&file).unwrap().replace("  { name = \"contract\", single = true },\n", "").replace(", use = \"portrait\"", "");
    std::fs::write(&file, plain).unwrap();
    let ws = seogo::store::Workspace::open(d.path(), None).unwrap();
    assert!(guide(&ws, Some("photos"), Some("en")).unwrap().contains("kind=\"avatar\""));
}

/// Whoever has pictures hears of the guide for them; no question more.
#[test]
fn the_interview_ends_with_the_pictures() {
    common::isolate_state();
    let d = tempfile::tempdir().unwrap();
    let ws = with_pictures(d.path(), "en");
    let text = || guide(&ws, Some("interview"), Some("en")).unwrap();
    assert!(text().contains("There are pictures in the folder `photos/`") && text().contains("Seven questions at most"));
    std::fs::remove_dir_all(d.path().join("photos")).unwrap();
    assert!(text().contains("only when the user said that they have pictures") && !text().contains("There are pictures in"));
}

/// The rules about people come with every state, in every language.
#[test]
fn pictures_of_real_people_and_minors() {
    common::isolate_state();
    let d = tempfile::tempdir().unwrap();
    for (lang, real, minor) in
        [("en", "A real person: only pictures the user already has", "looks like a minor"), ("ko", "\u{c2e4}\u{c81c} ", "\u{bbf8}\u{c131}\u{b144}\u{c790}")]
    {
        let root = d.path().join(lang);
        std::fs::create_dir(&root).unwrap();
        let ws = with_pictures(&root, lang);
        let text = guide(&ws, Some("photos"), Some(lang)).unwrap();
        assert!(text.contains(real) && text.contains(minor), "{text}");
        assert!(text.len() < 9500, "{lang}: {} bytes", text.len());
    }
}

/// An exact request is answered with a summary first, in every topic, and the topic of the world says so
/// about the answer that gives everything at once.
#[test]
fn an_exact_request_is_not_a_yes_yet() {
    common::isolate_state();
    let fx = common::fixture();
    let (en, ko) = ("also when the request is exact", "\u{bd80}\u{d0c1}\u{c774} \u{ad6c}\u{ccb4}\u{c801}\u{c774}\u{c5b4}\u{b3c4}");
    for topic in guide::TOPICS.iter().filter(|t| **t != STEPS_OF_ITS_OWN) {
        assert!(guide(&fx.ws, Some(topic), Some("en")).unwrap().contains(en) && guide(&fx.ws, Some(topic), Some("ko")).unwrap().contains(ko), "{topic}");
    }
    let world = guide(&fx.ws, Some("world"), Some("en")).unwrap();
    assert!(world.contains("is not yet that yes") && world.contains("\"write it down at once\" of the rule"), "{world}");
    // the card of this conversation is from before
    assert!(world.contains("From then on do not offer the first interview, in this conversation either"), "{world}");
}

/// While a shell does not find `seogo`, the texts say what stands in its place: one word that every
/// shell takes, or with quotation marks where the path needs them.
#[test]
fn the_texts_name_the_program_for_a_shell_without_the_path() {
    let at = |p: &str| guide::program("en", Some(std::path::Path::new(p)));
    let (drive, exe) = if cfg!(windows) { ("c:", "seogo.exe") } else { ("", "seogo") };
    let shown = drive.to_uppercase();
    for dir in ["/opt/ada/.local/bin", "/opt/\u{c18c}\u{b77c}/bin"] {
        assert!(at(&format!("{drive}{dir}/{exe}")).contains(&format!(" write `{shown}{dir}/{exe}` in its place")), "{}", at(&format!("{drive}{dir}/{exe}")));
    }
    let text = at(&format!("{drive}/opt/ada b/{exe}"));
    assert!(text.contains(&format!("`\"{shown}/opt/ada b/{exe}\"`")), "{text}");
    assert_eq!(text.contains("`& \""), cfg!(windows), "{text}");
    if cfg!(windows) {
        let text = at(r"\\?\UNC\files\bin\seogo.exe");
        assert!(text.contains(" write `//files/bin/seogo.exe` in its place"), "{text}");
    }
    // another program, and a path that a shell would read otherwise
    for p in ["/bin/other".to_string(), format!("{drive}/a$(b)/{exe}"), format!("{drive}/a`b/{exe}"), "/bin/seogo (deleted)".into()] {
        assert_eq!(at(&p), "", "{p}");
    }
    assert_eq!(guide::program("en", None), "");
    // `seogo guide` itself has it
    let fx = common::fixture();
    let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_seogo"));
    let o = c.args(["--workspace", &fx.root().to_string_lossy(), "guide", "panel", "--lang", "en"]).stdin(std::process::Stdio::null()).output().unwrap();
    let said = String::from_utf8_lossy(&o.stdout).to_string();
    assert!(said.contains("When a shell does not find `seogo`, write "), "{said}");
}

/// An agent sees the topics in the description of the tool: one that is not named there is not found.
#[test]
fn the_tool_names_every_topic() {
    let schema = serde_json::to_string(&schemars::schema_for!(seogo::server::GuideReq)).unwrap();
    for t in guide::TOPICS {
        assert!(schema.contains(t), "{t}: {schema}");
    }
}

/// What `seogo setup --connect` writes down about a bot.
fn connect_a_bot(ws: &seogo::store::Workspace) {
    let path = seogo::connect::record_path(&ws.root);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        path,
        format!("schema_version = 1\n[[connections]]\nclient = \"{}\"\ntarget = \"helper\"\nlang = \"en\"\n", seogo::connect::adapters()[0].client),
    )
    .unwrap();
}

/// Another computer: with a connected bot the way to look how far it is, and each step only when it is
/// asked for; without one the copy, as before.
#[test]
fn another_computer_step_by_step() {
    let fx = common::fixture();
    let text = |topic: &str, l: &str| guide(&fx.ws, Some(topic), Some(l)).unwrap();
    let copy = ["`seogo init <", "`seogo sync`", "`seogo setup --receive 30`"];
    let look = [" environment list --json`", " project setups --environment <id> --json`", "`other-pc-connect`", "`other-pc-work`", "`other-pc-see`"];
    for l in guide::languages() {
        // no bot is connected: the copy is here, and the way to the rest
        let t = text("other-pc", l);
        assert!(copy.iter().all(|c| t.contains(c)) && t.contains("topic `connect`") == (l == "en"), "{t}");
        assert!(t.contains("`other-pc-look`") && !t.contains(" environment list"), "{t}");
        assert!(!text("interview", l).contains("`other-pc`"));
    }
    let apart: Vec<String> = guide::languages().map(|l| text("other-pc-look", l)).collect();
    connect_a_bot(&fx.ws);
    for (l, look_alone) in guide::languages().zip(apart) {
        let t = text("other-pc", l);
        for part in look.iter().chain(&["`other-pc-copy`"]) {
            assert!(t.contains(part), "{l} {part}: {t}");
        }
        assert!(look[..2].iter().all(|p| look_alone.contains(p)), "{look_alone}");
        // what is remembered is looked at before the steps, and a second computer stays possible
        assert!(t.find("`memory_list`") < t.find("`other-pc-work`") && t.contains("`memory_list`"), "{t}");
        // the steps are not in it, and each has only its own
        assert!(copy.iter().all(|c| !t.contains(c)) && !t.contains("worker-start") && !t.contains("Add server"), "{t}");
        let (connect, work) = (text("other-pc-connect", l), text("other-pc-work", l));
        assert!(connect.contains("/docs/remote-servers") && connect.contains("Add server") && !connect.contains("worker-start"), "{connect}");
        assert!(connect.contains("`incompatible_runtime`") && connect.contains("Tailscale"), "{connect}");
        assert!(work.contains("worker-start --on <id> --worktree \"id:<") && work.contains("Only read.") && work.contains("`memory`"), "{work}");
        assert!(["`other-pc-see`", "`other-pc-helper`"].iter().all(|s| work.matches(s).count() == 1), "{work}");
        assert!(copy.iter().all(|c| text("other-pc-copy", l).contains(c)));
        // the home folder can be in the list of a computer, and is no project
        assert!(work.contains("`kind`") && work.contains("`git`") && work.contains("`~`"), "{work}");
        for t in [&t, &look_alone, &connect, &work] {
            // what to do with a link that comes into the chat is in every one of them
            assert!(t.contains("`Revoke`") && !t.contains('{') && !t.contains("<!--"), "{t}");
            // an agent gets all of it each time. (Start and rules are in it, too)
            assert!(t.len() < 7000, "{l}: {} bytes", t.len());
        }
        // said once, at the end of the first interview
        assert_eq!(text("interview", l).matches("`other-pc`").count(), 1);
    }
    // the list of topics has the topic and not its steps
    assert!(!en(&fx, None).contains("other-pc-"));
    // a record that says "no program", or cannot be read, is no bot
    for record in ["schema_version = 1\nnone = true\n", "schema_version = ["] {
        std::fs::write(seogo::connect::record_path(&fx.ws.root), record).unwrap();
        assert!(!en(&fx, Some("other-pc")).contains(" environment list"), "{record}");
    }
}

/// Something to see or to try on another computer, and the helper that can live there.
#[test]
fn a_helper_on_another_computer() {
    let fx = common::fixture();
    connect_a_bot(&fx.ws);
    for l in guide::languages() {
        let text = |topic: &str| guide(&fx.ws, Some(topic), Some(l)).unwrap();
        let (see, helper, role) = (text("other-pc-see"), text("other-pc-helper"), text("other-pc-role"));
        let (person, back) = (text("other-pc-person"), text("other-pc-back"));
        for part in [
            " browser tab create --environment <id>",
            " bot item add ",
            "--type question",
            "`remote_runtime_unavailable`",
            "`other-pc-helper`",
            "`other-pc-connect`",
            "`other-pc-work`",
            // a helper that was made and never got its way of working says so
            "SOUL.md",
            "`running.md`",
            // PowerShell takes an @e3 without quotes away
            "--element \"<ref>\"",
        ] {
            assert!(see.contains(part), "{l} {part}: {see}");
        }
        assert!(!see.contains("worker-start") && !see.contains("bot create"), "{see}");
        for part in [" bot create --offer --on <id> ", "`seogo guide other-pc-role ", "`message`", "`other-pc-person`", "`other-pc-see`"] {
            assert!(helper.contains(part), "{l} {part}: {helper}");
        }
        for part in ["--from \"<", "--person \"<", "`--speaks '<", "`--label '<", "`--no-face`", "`--daily ", "`other-pc-back`", " --item <"] {
            assert!(person.contains(part), "{l} {part}: {person}");
        }
        for part in [
            "`memory_list`",
            "`memory_add`",
            "`request_id`",
            "`request_id was already used`",
            "`private`",
            " orchestration reply --id <",
            "`--home`",
            "`To tell`",
        ] {
            assert!(back.contains(part), "{l} {part}: {back}");
        }
        // only the Home Chat of a helper knows what it started
        assert!(!helper.contains("--chat"), "{helper}");
        // the role is sent on as it is: nothing stands around it
        assert!(role.starts_with("## ") && !role.contains("seogo guide") && role.ends_with('\n'), "{role}");
        assert_eq!(role.trim(), computers(l).replace("\r\n", "\n").split("<!-- role -->").nth(1).unwrap().split("\n<!-- ").next().unwrap().trim());
        for part in ["`running.md`", " --to \"bot:<", " --file \"<", "ApplicationFrameHost", "`delivery: foreground`"] {
            assert!(role.contains(part), "{l} {part}: {role}");
        }
        for t in [&see, &helper, &person, &back, &role] {
            assert!(!t.contains('{') && !t.contains("<!--") && t.len() < 6000, "{l}: {} bytes: {t}", t.len());
        }
    }
}

/// The `message` that the command wrote, and its whole answer.
fn message(root: &std::path::Path, args: &[&str]) -> Result<(String, serde_json::Value), String> {
    let o = common::seogo().arg("--workspace").arg(root).args(["guide", "other-pc-role", "--from", "Main bot"]).args(args).output().unwrap();
    if !o.status.success() {
        return Err(String::from_utf8(o.stderr).unwrap());
    }
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    Ok((std::fs::read_to_string(v["message"].as_str().unwrap()).unwrap(), v))
}

/// What a helper gets when somebody goes along: the text that a room has of them, and no memory.
#[test]
fn somebody_goes_along_to_the_helper() {
    let fx = common::fixture();
    let root = fx.root();
    connect_a_bot(&fx.ws);
    fx.ws.memory().unwrap().unwrap().add("0001", "Likes the sea at night", &[], None, "test").unwrap();
    for (l, who, work) in [
        ("en", "## Who I speak as\n", "## How I work\n"),
        ("ko", "## \u{B204}\u{AD6C}\u{B85C} \u{B9D0}\u{D558}\u{B098}\n", "## \u{C77C}\u{D558}\u{B294} \u{BC95}\n"),
    ] {
        let role = guide(&fx.ws, Some("other-pc-role"), Some(l)).unwrap();
        // what goes into the instructions is between two lines that the text above it names
        let body = |t: &str| {
            let (asked, body) = t.split_once("\n---\n\n").unwrap();
            let (begin, end) = ("<!-- helper:begin -->", "<!-- helper:end -->");
            assert!(asked.contains(begin) && asked.contains(end), "{asked}");
            body.trim_end().strip_prefix(begin).unwrap().strip_suffix(end).unwrap().trim_start().to_string()
        };
        let (plain, v) = message(root, &["--lang", l]).unwrap();
        assert!(body(&plain).starts_with(role.trim()) && plain.contains("Main bot") && !plain.contains(who) && v["face"].is_null(), "{plain}");
        let (home, _) = message(root, &["--lang", l, "--home"]).unwrap();
        assert!(body(&home) == body(&plain) && home != plain, "{home}");

        let speaks = "Korean first, then `> ` and English";
        let (ada, v) = message(root, &["--lang", l, "--person", "Ada", "--speaks", speaks]).unwrap();
        let label = fx.ws.snapshot().unwrap().graph.nodes[fx.ws.snapshot().unwrap().graph.node("person", "0001").unwrap()].label.clone();
        assert!(ada.contains(&format!("`**{label}**:`")) && ada.contains(speaks) && v["label"] == label, "{ada}");
        assert_eq!((&v["docs"], &v["left_here"]), (&serde_json::json!(["PROFILE.md"]), &serde_json::json!(["NOTES.md"])));
        // it reads as one section: no heading in it is as high as its own
        let (before, section) = ada.split_once(who).unwrap();
        assert!(before.contains(work) && section.contains(&root_text(root, "people/0001-ada/PROFILE.md")), "{ada}");
        assert!(!section.lines().any(|x| x.starts_with("# ") || x.starts_with("## ")), "{section}");
        // neither what is remembered, nor the older file of it, nor a face that is not there
        assert!(!ada.contains("the sea at night") && !ada.contains("MEMORY") && !ada.contains(".webp") && v["face"].is_null(), "{ada}");
        // nothing is changed there while something waits to be told; the files of the talks go with the way home
        for t in [&ada, &home] {
            let (before, _) = t.split_once("\n---\n").unwrap();
            assert!(before.contains("`to-tell.md`") && before.contains("`told.md`") && !before.contains("automations create"), "{t}");
        }
        // without --daily one that is there goes, also with somebody else
        assert!(
            ada.contains("automations remove")
                && home.contains("automations remove")
                && section.contains("`to-tell.md`")
                && section.contains("--to \"bot:Main bot\""),
            "{home} {section}"
        );
        assert!(!plain.contains("`told.md`"), "{plain}");
        let (daily, _) = message(root, &["--lang", l, "--person", "Ada", "--daily", "21:30"]).unwrap();
        for part in [
            " --trigger daily --time 21:30 ",
            " --missed-run-grace-minutes 1440 ",
            " --precheck ",
            "`findstr /r [0-9]-[0-9] to-tell.md`",
            "`grep -q [0-9]-[0-9] to-tell.md`",
        ] {
            assert!(daily.contains(part), "{part}: {daily}");
        }
        for t in [&plain, &home, &ada, &daily] {
            assert!(!body(t).contains("<!--") && !t.contains("{text}") && !t.contains("{main}"), "{t}");
        }
    }
    // another text only when it is named, and no file with memories
    let notes = root_text(root, "people/0001-ada/NOTES.md");
    assert!(!message(root, &["--person", "0001"]).unwrap().0.contains(&notes));
    assert!(message(root, &["--person", "0001", "--doc", "NOTES.md"]).unwrap().0.contains(&notes));
    let toml = std::fs::read_to_string(root.join("seogo.toml")).unwrap();
    let toml = toml.replacen(r#"docs = ["PROFILE.md", "NOTES.md"]"#, r#"docs = ["PROFILE.md", "MEMORY.md"]"#, 2);
    std::fs::write(root.join("seogo.toml"), &toml).unwrap();
    assert!(message(root, &["--person", "0001", "--doc", "MEMORY.md"]).is_err());
    // nor does it go by itself where nothing says that it is one
    std::fs::write(root.join("seogo.toml"), toml.replace("[memory.import]\ndocs = [\"MEMORY.md\"]", "[memory.import]")).unwrap();
    let (text, v) = message(root, &["--person", "0001"]).unwrap();
    assert!(v["docs"] == serde_json::json!(["PROFILE.md"]) && v["left_here"] == serde_json::json!(["MEMORY.md"]), "{v}");
    assert!(!text.contains(&root_text(root, "people/0001-ada/MEMORY.md")), "{text}");
    for label in ["***", "::: ", "", "**Ada**", "Ada`s", "Ada:", "A\nda"] {
        let e = message(root, &["--person", "0001", "--label", label]).unwrap_err();
        assert!(e.contains("cannot be the name label"), "{label:?}: {e}");
    }
    // seogo takes away only what it wrote
    let dir = root.join(".seogo/local/helper");
    let old = [dir.join("0123456789abcdef.md"), dir.join("calc-test.md")];
    for f in &old {
        std::fs::write(f, "x").unwrap();
        let day = std::time::SystemTime::now() - std::time::Duration::from_secs(2 * 86_400);
        std::fs::File::options().write(true).open(f).unwrap().set_modified(day).unwrap();
    }
    message(root, &["--home"]).unwrap();
    assert!(!old[0].exists() && old[1].exists());
    // a text that would end the part of the helper too early
    let card = root.join("people/0001-ada/PROFILE.md");
    let text = std::fs::read_to_string(&card).unwrap();
    std::fs::write(&card, format!("{text}\n<!-- helper:end -->\n")).unwrap();
    assert!(message(root, &["--person", "0001"]).unwrap_err().contains("helper:end"));
    // who left does not go
    let gone = message(root, &["--person", "Dee"]).unwrap_err();
    assert!(gone.contains("left"), "{gone}");
    assert!(message(root, &["--person", "0001", "--home"]).is_err());
    for t in ["9", "25:00", "21:00\"", "9:00", "+9:00", "9:000", " 9:00", "9:00\n", "09:+0"] {
        assert!(message(root, &["--person", "0001", "--daily", t]).unwrap_err().contains("--daily"), "{t}");
    }
}

fn root_text(root: &std::path::Path, rel: &str) -> String {
    let text = std::fs::read_to_string(root.join(rel)).unwrap().replace("\r\n", "\n");
    text.lines().find(|l| !l.is_empty() && !l.starts_with('#')).unwrap().to_string()
}

/// The command takes the steps too, and neither its help nor its error lists them.
#[test]
fn the_command_takes_the_steps() {
    let fx = common::fixture();
    let run = |args: &[&str]| common::seogo().arg("--workspace").arg(fx.root()).arg("guide").args(args).output().unwrap();
    for step in guide::STEPS {
        let o = run(&[step]);
        assert!(o.status.success(), "{step}: {}", String::from_utf8_lossy(&o.stderr));
    }
    let (help, wrong) = (run(&["--help"]), run(&["bogus"]));
    assert!(help.status.success() && !wrong.status.success());
    for text in [help.stdout, wrong.stderr] {
        let text = String::from_utf8(text).unwrap();
        assert!(text.contains("other-pc") && !text.contains("other-pc-"), "{text}");
    }
}

/// Neither an address nor a link that opens a computer stands in a text, and reading writes nothing.
#[test]
fn no_address_of_another_computer() {
    let address = regex::Regex::new(r"\d+\.\d+\.\d+\.\d+|wss?://|://pair|pair\?").unwrap();
    for text in guide::languages().map(computers) {
        assert!(!address.is_match(text), "{:?}", address.find(text));
    }
    let fx = common::fixture();
    connect_a_bot(&fx.ws);
    let files = || {
        let mut all = vec![fx.root().to_path_buf()];
        let mut out = BTreeSet::new();
        while let Some(d) = all.pop() {
            for f in std::fs::read_dir(d).unwrap().flatten() {
                if f.path().is_dir() {
                    all.push(f.path())
                } else {
                    out.insert((f.path(), std::fs::read(f.path()).unwrap()));
                }
            }
        }
        out
    };
    let before = files();
    for topic in guide::STEPS.iter().chain(&["other-pc"]) {
        en(&fx, Some(topic));
    }
    assert!(files() == before);
}
