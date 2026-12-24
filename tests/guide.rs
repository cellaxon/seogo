//! `workspace_guide` and `seogo guide`: the steps of a setup in a conversation.
mod common;

use seogo::guide::{self, guide, next};
use std::collections::BTreeSet;

fn en(fx: &common::Fx, topic: Option<&str>) -> String {
    guide(&fx.ws, topic, Some("en")).unwrap()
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
}

#[test]
fn one_thing_comes_next() {
    assert_eq!(next(true, true, Some(0), Some(0), false), Some("check"));
    assert_eq!(next(false, true, Some(0), Some(0), false), Some("connect"));
    // the one person is the one seogo came with
    assert_eq!(next(false, false, Some(1), Some(1), false), Some("person"));
    assert_eq!(next(false, false, Some(2), Some(0), false), Some("room"));
    assert_eq!(next(false, false, Some(2), Some(1), false), Some("nightly"));
    assert_eq!(next(false, false, Some(2), Some(1), true), None);
    // a workspace of notes has neither people nor rooms
    assert_eq!(next(false, false, None, None, true), None);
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
            ("memory", vec!["`memory_add`"]),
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
            for topic in ["person", "room", "members", "rules", "keeper", "memory", "personal"] {
                let (text, what) = (text(topic), format!("{lang} {access} {rooms:?} {topic}"));
                let memory = matches!(topic, "memory" | "personal");
                for tool in ["`node_update`", "`node_suspend`", "`node_end`", "`node_restore`"] {
                    assert!(access == "full" || !text.contains(tool), "{what} {tool}: {text}");
                }
                assert!(access != "read-only" || !text.contains("`memory_") && !text.contains("memory_add("), "{what}: {text}");
                assert_eq!(text.contains("`room_token`"), rooms.is_some(), "{what}: {text}");
                assert!(!memory || access == "read-only" || text.contains("memory_add"), "{what}: {text}");
                assert!(!text.contains('{') || memory, "{what}: a place that was not filled in: {text}");
            }
            if access == "read-only" {
                for (topic, part) in
                    [("person", "`leave`"), ("person", "`people.jsonl`"), ("room", "`close`"), ("rules", "`rooms.jsonl`"), ("rules", "`rules/*`")]
                {
                    assert!(text(topic).contains(part), "{lang} {topic} {part}: {}", text(topic));
                }
                assert!(!text("personal").contains("`invent`:") && text("personal").contains("`unknown`:"));
            }
        }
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

/// A folder of `seogo init` and a second person, with some pictures that wait.
fn with_pictures(root: &std::path::Path, lang: &str) -> seogo::store::Workspace {
    let some = |s: &str| Some(s.to_string());
    let o = seogo::server::InitOptions {
        preset: some("personas"),
        starter: some("yes"),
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
    assert!(now.contains("in no git repository") && !now.contains('{'), "{now}");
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
    assert!(text().contains("They go into git") && !text().contains("ask once"));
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
    assert!(text().contains("- Registered, but not on this PC: photos/mira/01.png\n"), "{}", text());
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
    // what it names works as it is
    let entries = toml(&text);
    fx.write("seogo.toml", &fx.read("seogo.toml").replacen("kinds = [\n", &format!("kinds = [\n{entries}"), 1));
    let ws = seogo::store::Workspace::open(fx.root(), None).unwrap();
    assert_eq!(seogo::tools::check(&ws).unwrap()["errors"], serde_json::json!([]));
    let text = guide(&ws, Some("photos"), Some("en")).unwrap();
    assert!(text.contains("**Next:** the portrait of") && !text.contains("```"), "{text}");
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
        assert!(text.len() < 8000, "{lang}: {} bytes", text.len());
    }
}

/// An agent sees the topics in the description of the tool: one that is not named there is not found.
#[test]
fn the_tool_names_every_topic() {
    let schema = serde_json::to_string(&schemars::schema_for!(seogo::server::GuideReq)).unwrap();
    for t in guide::TOPICS {
        assert!(schema.contains(t), "{t}: {schema}");
    }
}
