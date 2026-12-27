//! The AGENTS.md template, its markers and updates, and the tool names it
//! and the docs use. The current tool names come from the server's tool
//! router; the tests below fail when the template, `agents::TOOL_RENAMES`,
//! the confirmation gates or the docs fall out of step with it.
//!
//! Locked lists (tests/fixtures/agents/): a tool rename or a template edit
//! has to be acknowledged there. `SEOGO_BLESS=1 cargo test --test agents`
//! rewrites them after you made the matching changes.

mod common;

use seogo::agents::{self, Doc, Status};
use seogo::server::Seogo;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn bless() -> bool {
    std::env::var("SEOGO_BLESS").is_ok_and(|v| v == "1")
}

fn locked(rel: &str, now: &str, what: &str) {
    let p = repo().join("tests/fixtures/agents").join(rel);
    if bless() {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, now).unwrap();
        return;
    }
    let was = std::fs::read_to_string(&p).unwrap_or_default().replace("\r\n", "\n");
    assert_eq!(was, now, "{what}\n(after the changes: SEOGO_BLESS=1 cargo test --test agents, then commit {})", p.display());
}

#[test]
fn tool_list_is_locked() {
    let now = Seogo::tool_names().join("\n") + "\n";
    locked(
        "tool-names.txt",
        &now,
        "The tool list changed. For a renamed tool: add (old, new) to agents::TOOL_RENAMES, \
         change the name in templates/AGENTS.md and raise the `v` of every section that names it, \
         and fix docs/ and adapters/. For a new tool: name it in the template's tools section.",
    );
}

#[test]
fn template_versions_are_locked() {
    let tpl = agents::template();
    let now: String = tpl.sections().map(|s| format!("{} v{} {}\n", s.id, s.v, agents::sha(&s.body))).collect();
    locked(
        "template.lock",
        &now,
        "A template section changed. Raise its `v` in templates/AGENTS.md when its text changes \
         (workspaces see the new version in `seogo doctor`), and keep `v` when only the lock is new.",
    );
    // a version never goes down and a text change needs a new version
    let p = repo().join("tests/fixtures/agents/template.lock");
    let was = std::fs::read_to_string(p).unwrap_or_default();
    for line in was.lines() {
        let f: Vec<&str> = line.split(' ').collect();
        if let Some(s) = tpl.section(f[0]) {
            let v: u32 = f[1].trim_start_matches('v').parse().unwrap();
            assert!(s.v >= v, "section {} went from v{v} to v{}", s.id, s.v);
            assert!(s.v > v || agents::sha(&s.body) == f[2], "section {} changed without a new version (still v{v})", s.id);
        }
    }
}

#[test]
fn template_names_every_tool_and_only_current_ones() {
    let tools = Seogo::tool_names();
    let uses = agents::scan_tool_names(agents::TEMPLATE, &tools);
    let bad: Vec<_> = uses.iter().filter(|u| u.kind != "current").collect();
    assert!(bad.is_empty(), "template: {bad:?}");
    // these are listed only where writes are answered first, which is not the
    // default: the template names them when that changes
    for t in tools.iter().filter(|t| ![seogo::saver::FLUSH, seogo::resolve::TOOL].contains(&t.as_str())) {
        assert!(uses.iter().any(|u| &u.name == t), "the template's tools section does not name {t}");
    }
}

#[test]
fn renames_gates_and_tools_agree() {
    let tools = Seogo::tool_names();
    for (old, new, _) in agents::TOOL_RENAMES {
        assert!(!tools.iter().any(|t| t == old), "{old} is a tool again; drop it from TOOL_RENAMES");
        assert!(tools.iter().any(|t| t == new), "TOOL_RENAMES points {old} at {new}, which is no tool");
    }
    // confirmation gates are tool names, optionally with a variant
    for g in seogo::perms::GATES {
        let base = g.split(':').next().unwrap();
        assert!(tools.iter().any(|t| t == base), "gate {g} names no tool");
    }
    for (old, new) in seogo::perms::OLD_GATES {
        assert!(seogo::perms::GATES.contains(new), "old gate {old} points at {new}, which is no gate");
    }
}

fn md_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            md_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "md" || x == "json" || x == "toml") {
            out.push(p);
        }
    }
}

#[test]
fn docs_and_adapters_use_current_tool_names() {
    let tools = Seogo::tool_names();
    let mut files = vec![repo().join("README.md"), repo().join("templates/AGENTS.md")];
    for d in ["docs", "adapters", "examples"] {
        md_files(&repo().join(d), &mut files);
    }
    md_files(&repo().join("locales"), &mut files);
    if repo().join("README.ko.md").is_file() {
        files.push(repo().join("README.ko.md"));
    }
    let mut bad = Vec::new();
    for f in files {
        let text = std::fs::read_to_string(&f).unwrap();
        for u in agents::scan_tool_names(&text, &tools).into_iter().filter(|u| u.kind != "current") {
            bad.push(format!("{}:{}: {} ({:?})", f.strip_prefix(repo()).unwrap().display(), u.line, u.name, u.instead));
        }
    }
    assert!(bad.is_empty(), "old or unknown tool names:\n{}", bad.join("\n"));
}

#[test]
fn scan_finds_old_and_unknown_names_but_not_words() {
    let tools = Seogo::tool_names();
    let text = "Call `bundle` once.\nUse `get(id)`.\n`node_delete` ends people.\nThe tool `node_frobnicate` does it.\n\
                Check with `check` first.\nThe tool `query` reads.\n`node_end:purge` and `memory_*`.\nSet `node_type` and `memory_write` in the config.\n\
                `node_delete` was renamed to `node_end`.\n";
    let u = agents::scan_tool_names(text, &tools);
    let find = |n: &str| u.iter().find(|x| x.name == n).cloned();
    assert_eq!(find("bundle"), None, "a one-word old name outside a call or a tool line is a word");
    assert_eq!(find("check"), None);
    assert_eq!(find("get").unwrap().instead.as_deref(), Some("node_get"));
    assert_eq!(find("query").unwrap().kind, "old");
    let del: Vec<_> = u.iter().filter(|x| x.name == "node_delete").collect();
    assert_eq!(del.len(), 1, "a line about the rename is skipped: {u:?}");
    assert_eq!(del[0].instead.as_deref(), Some("node_end"));
    assert_eq!(find("node_frobnicate").unwrap().kind, "unknown");
    assert_eq!(find("node_end").unwrap().kind, "current");
    assert_eq!(find("node_type"), None, "a config key on a line without tools");
    assert_eq!(find("memory_write"), None);
}

#[test]
fn a_new_file_is_the_whole_template() {
    let p = agents::plan_text(None).unwrap();
    assert!(!p.exists);
    let text = p.new_text.unwrap();
    let doc = Doc::parse(&text).unwrap();
    for s in doc.sections() {
        assert_eq!(s.sha.as_deref(), Some(agents::sha(&s.body).as_str()), "{}", s.id);
    }
    assert!(text.contains("# Agent instructions"));
    // applying again changes nothing
    let again = agents::plan_text(Some(&text)).unwrap();
    assert!(again.new_text.is_none(), "{:?}", again.sections);
    assert!(again.sections.iter().all(|s| matches!(s.status, Status::Current | Status::Values)), "{:?}", again.sections);
}

/// A file as an older seogo wrote it: one section with the text of a release.
fn older(text: &str, id: &str) -> String {
    let (v, file) = match id {
        "tools" => (3, include_str!("fixtures/agents/tools.v3.md")),
        "outage" => (2, include_str!("fixtures/agents/outage.v2.md")),
        _ => panic!("no older text of {id}"),
    };
    let old = file.replace("\r\n", "\n").trim_end().to_string();
    let doc = Doc::parse(text).unwrap();
    let s = doc.section(id).unwrap();
    let begin = format!("<!-- seogo:agents begin id={id} v={} sha={} -->", s.v, s.sha.clone().unwrap());
    let old_begin = format!("<!-- seogo:agents begin id={id} v={v} sha={} -->", agents::sha(&old));
    text.replace(&begin, &old_begin).replace(&s.body, &old)
}

/// Every version before the one of the template is in the list, once.
#[test]
fn the_sections_of_earlier_releases_are_known() {
    let mut want: Vec<(String, u32)> = agents::template().sections().flat_map(|s| (1..s.v).map(|v| (s.id.clone(), v)).collect::<Vec<_>>()).collect();
    let mut have: Vec<(String, u32)> = agents::SHIPPED.iter().map(|(id, v, _)| (id.to_string(), *v)).collect();
    want.sort();
    have.sort();
    assert_eq!(have, want, "a template section got a new `v`: add the version it had, with its line of template.lock, to agents::SHIPPED");
}

/// seogo up to 0.3.1 gave an edited section a sha that fits its text.
#[test]
fn an_edited_section_with_a_fitting_sha_is_still_an_edit() {
    let edit = |text: &str, id: &str, from: &str, to: &str| {
        let doc = Doc::parse(text).unwrap();
        let s = doc.section(id).unwrap();
        assert!(s.body.contains(from), "{id}");
        let body = s.body.replace(from, to);
        text.replace(&s.body, &body).replace(s.sha.as_ref().unwrap(), &agents::sha(&body))
    };
    let fresh = agents::render_template();
    for text in [
        // the version is the one of the template
        edit(&fresh, "memory", "Write facts, not guesses.", "Write facts."),
        // an older one
        edit(&older(&fresh, "outage"), "outage", "seogo", "our seogo"),
    ] {
        let p = agents::plan_text(Some(&text)).unwrap();
        assert_eq!((p.count(Status::Modified), p.count(Status::Outdated)), (1, 0), "{:?}", p.sections);
        assert!(p.new_text.is_none(), "nothing to write");
    }
}

/// Two PCs with different versions do not replace each other's text.
#[test]
fn a_section_of_a_newer_seogo_is_left_alone() {
    let fresh = agents::render_template();
    let text = fresh.replace("begin id=memory v=2 ", "begin id=memory v=99 ");
    assert_ne!(text, fresh);
    for text in [text.clone(), text.replace("Write facts, not guesses.", "Write facts.")] {
        let p = agents::plan_text(Some(&text)).unwrap();
        assert_eq!(p.count(Status::Newer), 1, "{:?}", p.sections);
        assert!(p.new_text.is_none());
    }
}

#[test]
fn untouched_old_sections_are_replaced_and_edited_ones_only_shown() {
    let fresh = agents::render_template();
    // an untouched older section: replaced
    let mut text = older(&fresh, "tools");
    // an edited section (its text no longer matches its sha): kept, with a diff
    text = text.replace("Never delete. A wrong entry", "Never delete anything. A wrong entry");
    // filled-in values: never touched
    text = text.replace("<APPROVER>", "The owner");
    // the user's own text around the sections stays
    text = format!("{text}\n## Our own rules\n\nKeep this.\n");
    let p = agents::plan_text(Some(&text)).unwrap();
    let st = |id: &str| p.sections.iter().find(|s| s.id == id).unwrap().clone();
    assert_eq!(st("tools").status, Status::Outdated);
    assert!(st("tools").diff.as_ref().is_some_and(|d| !d.is_empty()), "the plan shows what will change");
    assert_eq!(st("memory").status, Status::Modified);
    assert!(st("memory").diff.unwrap().contains("+- Never delete. A wrong entry"));
    assert_eq!(st("values").status, Status::Values);
    assert_eq!(st("confirm").status, Status::Current);
    let out = p.new_text.unwrap();
    let doc = Doc::parse(&out).unwrap();
    assert_eq!(doc.section("tools").unwrap().body, agents::template().section("tools").unwrap().body);
    assert!(out.contains("Never delete anything."), "the edited section stays");
    assert!(out.contains("The owner"), "values stay");
    assert!(out.ends_with("## Our own rules\n\nKeep this.\n"), "text outside the markers stays");
    // the edit is still reported on the next run, and nothing else changes
    let p2 = agents::plan_text(Some(&out)).unwrap();
    assert!(p2.new_text.is_none());
    assert_eq!(p2.count(Status::Modified), 1);
}

#[test]
fn sections_are_added_to_an_existing_file_without_touching_it() {
    let text = "# Our team\r\n\r\nRules we wrote.\r\n";
    let p = agents::plan_text(Some(text)).unwrap();
    assert!(p.exists);
    assert_eq!(p.count(Status::Missing), agents::template().sections().count());
    let out = p.new_text.unwrap();
    assert!(out.starts_with("# Our team\r\n\r\nRules we wrote.\r\n\r\n<!-- seogo:agents begin id=values"), "{out}");
    assert!(!out.replace("\r\n", "").contains('\n'), "CRLF stays CRLF");
    assert!(!out.contains("# Agent instructions"), "no second title");
    // a copy from the web page (no sha) that matches the template counts as current
    let web = agents::TEMPLATE.to_string();
    let p = agents::plan_text(Some(&web)).unwrap();
    assert!(p.sections.iter().all(|s| matches!(s.status, Status::Current | Status::Values)), "{:?}", p.sections);
    assert!(p.new_text.is_some(), "the markers get their sha");
    // a copy without sha that someone edited is an edit
    let edited = web.replace("Write facts, not guesses.", "Write facts.");
    let p = agents::plan_text(Some(&edited)).unwrap();
    assert_eq!(p.sections.iter().find(|s| s.id == "memory").unwrap().status, Status::Modified);
}

/// A file with both kinds of line ends, a byte order mark and no newline at
/// its end: only the section that seogo replaces changes.
#[test]
fn everything_outside_a_replaced_section_keeps_its_bytes() {
    let old = older(&agents::render_template(), "tools");
    let begin = old.find("<!-- seogo:agents begin id=tools").unwrap();
    let end = old.find("<!-- seogo:agents end id=tools -->\n").unwrap() + "<!-- seogo:agents end id=tools -->\n".len();
    // CRLF before the section, LF in it and after it, but for one line
    let before = format!("\u{feff}{}", old[..begin].replace('\n', "\r\n"));
    let after = format!("{}\nOurs, one line.\r\nAnother.  \nno newline", &old[end..]);
    let out = agents::plan_text(Some(&format!("{before}{}{after}", &old[begin..end]))).unwrap().new_text.unwrap();
    assert!(out.starts_with(&before) && out.ends_with(&after), "{out:?}");
    let tools = &out[before.len()..out.len() - after.len()];
    assert!(agents::render_template().contains(tools) && tools.contains("id=tools"), "{tools:?}");
    // a missing section after a last line without a newline
    let out = agents::plan_text(Some("a\nb\r\nc")).unwrap().new_text.unwrap();
    assert!(out.starts_with("a\nb\r\nc\r\n\r\n<!-- seogo:agents begin id=values"), "{out:?}");
    // one after a section whose end marker has no newline
    let first = agents::render_template();
    let first = &first[first.find("<!-- seogo:agents begin id=values").unwrap()..];
    let first = &first[..first.find("<!-- seogo:agents end id=values -->").unwrap() + "<!-- seogo:agents end id=values -->".len()];
    let out = agents::plan_text(Some(first)).unwrap().new_text.unwrap();
    assert!(out.starts_with(&format!("{first}\n\n<!-- seogo:agents begin id=room-prep")), "{out}");
}

/// A section copied without a sha and edited has no sha that fits: when
/// another section changes, seogo must not give it one, or the next version
/// takes the edited text for its own and replaces it.
#[test]
fn an_edited_section_without_a_sha_stays_an_edited_one() {
    let edited = agents::TEMPLATE.replace("\r\n", "\n").replace("Write facts, not guesses.", "Write facts.");
    let out = agents::plan_text(Some(&edited)).unwrap().new_text.unwrap();
    let doc = Doc::parse(&out).unwrap();
    assert_eq!(doc.section("memory").unwrap().sha, None);
    assert!(doc.section("tools").unwrap().sha.is_some(), "the unedited ones get theirs");
    let again = agents::plan_text(Some(&out)).unwrap();
    assert_eq!(again.sections.iter().find(|s| s.id == "memory").unwrap().status, Status::Modified);
}

#[test]
fn broken_markers_are_refused_and_unknown_sections_kept() {
    for bad in [
        "<!-- seogo:agents begin id=tools v=1 -->\nno end\n",
        "<!-- seogo:agents end id=tools -->\n",
        "<!-- seogo:agents begin id=a v=1 -->\n<!-- seogo:agents begin id=b v=1 -->\n",
        "<!-- seogo:agents begin id=a v=1 -->\n<!-- seogo:agents end id=b -->\n",
        "<!-- seogo:agents begin id=a v=1 -->\n<!-- seogo:agents end id=a -->\n<!-- seogo:agents begin id=a v=1 -->\n<!-- seogo:agents end id=a -->\n",
        "<!-- seogo:agents begin id=a version=1 -->\n",
    ] {
        assert!(agents::plan_text(Some(bad)).is_err(), "{bad}");
    }
    let mut text = agents::render_template();
    text.push_str("\n<!-- seogo:agents begin id=gone v=3 -->\nold\n<!-- seogo:agents end id=gone -->\n");
    let p = agents::plan_text(Some(&text)).unwrap();
    assert_eq!(p.sections.iter().find(|s| s.id == "gone").unwrap().status, Status::Retired);
    assert!(p.new_text.is_none(), "a retired section is left alone");
}

fn status_of<'a>(r: &'a Value, step: &str) -> &'a Value {
    r["actions"].as_array().unwrap().iter().find(|a| a["step"] == step).unwrap_or_else(|| panic!("{step}: {r}"))
}

#[test]
fn setup_plans_and_applies_the_agents_file() {
    let fx = common::fixture();
    fx.write(".seogo/setup.toml", "schema_version = 1\n[agents]\n");
    let plan = seogo::setup::setup(&fx.ws, false).unwrap();
    assert_eq!(status_of(&plan, "AGENTS.md")["status"], "would", "{plan}");
    assert!(!fx.root().join("AGENTS.md").exists(), "the plan writes nothing");
    let done = seogo::setup::setup(&fx.ws, true).unwrap();
    assert_eq!(status_of(&done, "AGENTS.md")["status"], "done", "{done}");
    // the template with the values of this folder in their places
    let (made, plain) = (fx.read("AGENTS.md"), agents::render_template());
    let differ: Vec<_> = made.lines().zip(plain.lines()).filter(|(a, b)| a != b).collect();
    assert_eq!((made.lines().count(), differ.len()), (plain.lines().count(), 6), "{differ:?}");
    let section = agents::Doc::parse(&made).unwrap();
    assert!(agents::placeholders(&section).is_empty() && differ[1].0.contains("the owner of this folder"), "{differ:?}");
    let d = seogo::setup::doctor(&fx.ws);
    assert!(!d["items"].as_array().unwrap().iter().any(|i| i["code"] == "agents_values"), "{d}");
    let again = seogo::setup::setup(&fx.ws, false).unwrap();
    assert_eq!(status_of(&again, "AGENTS.md")["status"], "ok", "{again}");
    // an edited section: the plan shows it and apply leaves it
    let edited = fx.read("AGENTS.md").replace("Write facts, not guesses.", "Write facts.");
    fx.write("AGENTS.md", &edited);
    let r = seogo::setup::setup(&fx.ws, true).unwrap();
    assert_eq!(status_of(&r, "AGENTS.md edited sections")["status"], "manual", "{r}");
    assert_eq!(fx.read("AGENTS.md"), edited);
    // a path outside the workspace is refused when setup.toml loads
    fx.write(".seogo/setup.toml", "schema_version = 1\n[agents]\nfile = \"../AGENTS.md\"\n");
    assert!(seogo::setup::setup(&fx.ws, false).unwrap_err().contains("agents.file"));
}

#[test]
fn doctor_reports_old_names_versions_and_values() {
    let fx = common::fixture();
    // no [agents]: an AGENTS.md without seogo sections is checked for names only
    fx.write("AGENTS.md", "# Rules\n\nAt the start call the `bundle` tool, then `node_get`.\n");
    let d = seogo::setup::doctor(&fx.ws);
    let items: Vec<&Value> = d["items"].as_array().unwrap().iter().filter(|i| i["check"] == "AGENTS.md").collect();
    assert_eq!(items.len(), 1, "{d}");
    assert_eq!(items[0]["status"], "warn");
    assert!(items[0]["detail"].as_str().unwrap().contains("line 3: `bundle` is an old tool name, now `context_bundle`"), "{d}");
    // an older untouched section and unfilled values
    fx.write("AGENTS.md", &older(&agents::render_template(), "outage"));
    let d = seogo::setup::doctor(&fx.ws);
    let text = d["items"].to_string();
    assert!(text.contains("template sections behind this seogo: outage"), "{d}");
    // a blank is no work for `seogo setup`: which file, which line
    let blanks = d["items"].as_array().unwrap().iter().find(|i| i["code"] == "agents_values").unwrap_or_else(|| panic!("{d}"));
    let line = fx.read("AGENTS.md").lines().position(|l| l.contains("<APPROVER>")).unwrap() + 1;
    assert!(blanks["check"] == "AGENTS.md" && blanks["detail"].as_str().unwrap().contains(&format!("values to fill in: <APPROVER> (line {line})")), "{d}");
    let said = seogo::mend::text(&json!({"items": [blanks]}), &json!({}), Some("en"));
    assert!(said.contains("AGENTS.md") && said.contains("blanks") && !said.contains("setup --apply"), "{said}");
    // with [agents], a missing file is a warning
    std::fs::remove_file(fx.root().join("AGENTS.md")).unwrap();
    fx.write(".seogo/setup.toml", "schema_version = 1\n[agents]\n");
    let d = seogo::setup::doctor(&fx.ws);
    assert!(d["items"].to_string().contains("`seogo setup --apply` creates it"), "{d}");
}
