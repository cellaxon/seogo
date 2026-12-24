//! `workspace_guide` and `seogo guide`: the steps of a setup in a conversation.
mod common;

use seogo::guide::{self, guide, next};
use std::collections::BTreeSet;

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
    assert_eq!(en, guide::parts("ko"));
    assert_eq!(placeholders(include_str!("../locales/guide.en.md")), placeholders(include_str!("../locales/guide.ko.md")));
    // whatever else stands in braces would be taken out of the text without a word
    let odd = regex::Regex::new(r"\{[^a-z}][^}]*\}|\{[a-z]*[^a-z}][^}]*\}").unwrap();
    for text in [include_str!("../locales/guide.en.md"), include_str!("../locales/guide.ko.md")] {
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
    assert!(text.contains("- This PC: set up\n") && text.contains("topic `nightly`"), "{text}");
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
        let o = std::process::Command::new(env!("CARGO_BIN_EXE_seogo")).args(args).output().unwrap();
        (o.status.success(), String::from_utf8_lossy(&o.stdout).to_string())
    };
    let code = regex::Regex::new("`seogo ([a-z]+)([^`]*)`").unwrap();
    let option = regex::Regex::new("--[a-z][a-z-]*").unwrap();
    let mut seen = BTreeSet::new();
    for text in [include_str!("../locales/guide.en.md"), include_str!("../locales/guide.ko.md")] {
        for c in code.captures_iter(text) {
            seen.insert((c[1].to_string(), option.find_iter(&c[2]).map(|o| o.as_str().to_string()).collect::<Vec<_>>()));
        }
    }
    assert!(seen.len() > 5, "{seen:?}");
    for (command, options) in seen {
        let (ok, help) = seogo(&[&command, "--help"]);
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
    let o = seogo::server::InitOptions { preset: some("personas"), starter: some("yes"), access: some("full"), port: some("47999"), ..Default::default() };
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
            ("keeper", vec![name.as_str(), "`workspace_keeper`"]),
            ("care", vec![env!("CARGO_PKG_VERSION")]),
            ("person", vec!["`node_suspend`"]),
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
                starter: some("yes"),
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

/// The rules that keep a setup in a chat safe are in every text.
#[test]
fn every_text_begins_with_the_rules() {
    let fx = common::fixture();
    for lang in guide::languages() {
        for topic in guide::TOPICS.iter().map(|t| Some(*t)).chain([None]) {
            let text = guide(&fx.ws, topic, Some(lang)).unwrap();
            for part in ["`seogo token`", "`--plan`", "`--yes`"] {
                assert!(text.contains(part), "{lang} {topic:?} {part}: {text}");
            }
        }
    }
}
