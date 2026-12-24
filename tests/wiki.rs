//! Wiki layer: links, backlinks, lint, page writes, index and log.
mod common;
use seogo::store::Workspace;
use seogo::{tools, wiki};

#[test]
fn lint_finds_problems() {
    let fx = common::fixture();
    // nothing links to gamma
    let index = fx.read("wiki/index.md").replace("- [Gamma](pages/gamma.md)\n", "");
    fx.write("wiki/index.md", &index);
    let v = wiki::lint_ws(&fx.ws, 50).unwrap();
    assert_eq!(v["pages"], 4);
    assert_eq!(v["broken_links"]["count"], 1, "{v}");
    assert_eq!(v["broken_links"]["items"][0]["target"], "nope.md");
    assert_eq!(v["orphans"]["items"], serde_json::json!(["wiki/pages/gamma.md"]), "{v}");
    assert_eq!(v["contradiction_candidates"]["count"], 1, "{v}");
    assert_eq!(v["contradiction_candidates"]["items"][0]["key"], "revenue");
    // gamma has a number and no source; beta cites a source; alpha has a value line without a link
    let un: Vec<String> = v["unsourced_claims"]["items"].as_array().unwrap().iter().map(|x| x["page"].as_str().unwrap().to_string()).collect();
    assert!(un.contains(&"wiki/pages/gamma.md".to_string()) && !un.contains(&"wiki/pages/beta.md".to_string()), "{un:?}");
}

#[test]
fn lint_ignores_code_short_keys_and_bare_url_sources() {
    let fx = common::fixture();
    fx.write(
        "wiki/pages/delta.md",
        "# Delta\n\nRevenue: 20% of sales.\n- -x: 3 units\nPath: `/opt/lib1:$PATH`\n[1]: https://example.com/a1\nSee: https://example.com/b2\n\nSource: https://example.com/report (checked 2026-01-01)\n",
    );
    // Same link-definition and URL keys on a second page must not look like a contradiction.
    fx.write("wiki/pages/epsilon.md", "# Epsilon\n\n[1]: https://example.com/z9\nSee: https://example.com/c3\n");
    let v = wiki::lint_ws(&fx.ws, 50).unwrap();
    let keys: Vec<&str> = v["contradiction_candidates"]["items"].as_array().unwrap().iter().map(|x| x["key"].as_str().unwrap()).collect();
    assert_eq!(keys, vec!["revenue"], "{v}");
    let un: Vec<&str> = v["unsourced_claims"]["items"].as_array().unwrap().iter().map(|x| x["page"].as_str().unwrap()).collect();
    assert!(!un.contains(&"wiki/pages/delta.md"), "{un:?}");
}

#[test]
fn page_get_has_backlinks() {
    let fx = common::fixture();
    let v = wiki::page_get(&fx.ws, "wiki/pages/beta").unwrap();
    let back: Vec<&str> = v["backlinks"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    assert!(back.contains(&"wiki/pages/alpha.md") && back.contains(&"wiki/index.md"), "{back:?}");
    assert_eq!(v["links"], serde_json::json!(["wiki/pages/alpha.md"]));
    assert_eq!(wiki::page_get(&fx.ws, "Alpha").unwrap()["title"], "Alpha");
}

#[test]
fn create_update_archive_maintain_index_and_log() {
    let fx = common::fixture();
    let c = common::hr();
    let o = wiki::WriteOpts { caller: &c, dry_run: false, confirm: None };
    let v = wiki::page_create(&fx.ws, "Delta Plan", "Links to [[Alpha]].", None, &o).unwrap();
    assert_eq!(v["path"], "wiki/pages/delta-plan.md");
    let idx = fx.read("wiki/index.md");
    assert!(idx.contains("- [Delta Plan](pages/delta-plan.md)") && idx.contains("- [Gamma](pages/gamma.md)"), "{idx}");
    assert!(fx.read("wiki/log.md").contains("create [Delta Plan]"));
    assert!(wiki::page_create(&fx.ws, "Delta Plan", "again", None, &o).is_err());
    wiki::page_update(&fx.ws, "Delta Plan", "# Delta Plan\n\nRewritten.\n", &o).unwrap();
    assert_eq!(fx.read("wiki/pages/delta-plan.md"), "# Delta Plan\n\nRewritten.\n");
    assert!(wiki::page_update(&fx.ws, "wiki/index", "x", &o).is_err(), "index is generated");
    wiki::page_archive(&fx.ws, "Gamma", "superseded", &o).unwrap();
    assert!(fx.read("wiki/pages/gamma.md").contains("status: archived"));
    assert!(!fx.read("wiki/index.md").contains("Gamma"));
    let h = wiki::history(&fx.ws, "Delta Plan").unwrap();
    assert_eq!(h["changes_by_seogo"].as_array().unwrap().len(), 2);
    let r = wiki::ingest(&fx.ws, "Market Note", "raw text 42%", Some("https://example.com"), &o).unwrap();
    assert!(fx.read(r["raw_path"].as_str().unwrap()).contains("source: \"https://example.com\""));
}

#[test]
fn dry_run_and_read_only() {
    let fx = common::fixture();
    let c = common::hr();
    let v = wiki::page_create(&fx.ws, "Epsilon", "x", None, &wiki::WriteOpts { caller: &c, dry_run: true, confirm: None }).unwrap();
    assert_eq!(v["dry_run"], true);
    assert!(!fx.root().join("wiki/pages/epsilon.md").exists());
    let cfg = fx.read("seogo.toml").replace("read_only = false\nroots", "read_only = true\nroots");
    fx.write("seogo.toml", &cfg);
    let e = wiki::page_create(&fx.ws, "Epsilon", "x", None, &wiki::WriteOpts { caller: &c, dry_run: false, confirm: None }).unwrap_err();
    assert!(e.contains("read-only"), "{e}");
}

#[test]
fn wiki_writes_are_well_formed() {
    let fx = common::fixture();
    let c = common::hr();
    let o = wiki::WriteOpts { caller: &c, dry_run: false, confirm: None };
    // frontmatter cannot be injected through the title
    assert!(wiki::page_create(&fx.ws, "Injected\nstatus: archived", "x", None, &o).is_err());
    wiki::page_create(&fx.ws, "Odd: \"quoted\" # title", "x", Some("odd"), &o).unwrap();
    let p = wiki::page_get(&fx.ws, "wiki/pages/odd").unwrap();
    assert_eq!(p["title"], "Odd: \"quoted\" # title", "{p}");
    assert_eq!(p["status"], "active");
    // the log links relative to its own folder, so lint finds no broken link there
    let lint = wiki::lint_ws(&fx.ws, 100).unwrap();
    let broken: Vec<&str> = lint["broken_links"]["items"].as_array().unwrap().iter().map(|b| b["page"].as_str().unwrap()).collect();
    assert!(!broken.contains(&"wiki/log.md"), "{lint}");
    // archiving replaces the status key instead of adding a second one
    fx.write("wiki/pages/beta.md", "---\ntitle: Beta\nstatus: active\n---\n\n# Beta\n");
    wiki::page_archive(&fx.ws, "wiki/pages/beta", "old: no\nlonger", &o).unwrap();
    let t = fx.read("wiki/pages/beta.md");
    assert_eq!(t.matches("status:").count(), 1, "{t}");
    assert_eq!(wiki::page_get(&fx.ws, "wiki/pages/beta").unwrap()["status"], "archived");
    // the index and log are never archived; ingest needs a usable title
    assert!(wiki::page_archive(&fx.ws, "wiki/index", "x", &o).is_err());
    assert!(wiki::ingest(&fx.ws, "!!!", "x", None, &o).is_err());
    // secrets are refused in pages too
    assert!(wiki::page_create(&fx.ws, "Keys", "password: hunter2", None, &o).is_err());
}

// ------------------------------------------------------------------ areas

fn add_areas(fx: &common::Fx, pages: &str, areas: &str) {
    let cfg = fx.read("seogo.toml").replacen("pages = [\"wiki/**/*.md\"]", pages, 1);
    fx.write("seogo.toml", &format!("{cfg}\n{areas}"));
}

fn opts(c: &seogo::perms::Caller) -> wiki::WriteOpts<'_> {
    wiki::WriteOpts { caller: c, dry_run: false, confirm: None }
}

#[test]
fn old_single_wiki_table_still_loads_with_the_same_rules() {
    let fx = common::fixture();
    let cfg = fx.ws.config().unwrap();
    let w = cfg.wiki.as_ref().unwrap();
    assert!(w.areas.is_empty());
    let r = w.rules("wiki/pages/alpha.md");
    assert_eq!((r.area, r.read_only, r.page_dir.as_deref(), r.lint_unsourced, r.stale_days), (None, false, Some("wiki/pages"), true, 365));
    assert!(w.any_writable());
}

#[test]
fn areas_make_a_folder_read_only_and_set_lint_rules() {
    let fx = common::fixture();
    fx.write("decisions/0001-adopt.md", "---\ntitle: Adopt\nupdated: 2000-01-01\n---\n\n# Adopt\n\nBudget: 40% more.\n");
    fx.write("wiki/business/plan.md", "---\ntitle: Plan\nupdated: 2000-01-01\n---\n\n# Plan\n\nSee [[Alpha]]. Revenue grew 40% last year.\n");
    fx.write("wiki/pages/old.md", "---\ntitle: Old\nupdated: 2000-01-01\n---\n\n# Old\n\nSee [[Alpha]]. Costs fell 12%.\n");
    add_areas(
        &fx,
        "pages = [\"wiki/**/*.md\", \"decisions/*.md\"]",
        "[[wiki.areas]]\npath = \"decisions\"\nread_only = true\nstale_days = 100000\n\n[[wiki.areas]]\npath = \"wiki/business\"\nlint_unsourced = false\nstale_days = 100000\n",
    );
    let c = common::hr();
    // decisions: readable, not writable by any wiki tool
    let d = wiki::page_get(&fx.ws, "decisions/0001-adopt").unwrap();
    assert_eq!((d["area"].as_str(), d["read_only"].as_bool()), (Some("decisions"), Some(true)), "{d}");
    let e = wiki::page_update(&fx.ws, "decisions/0001-adopt", "# Adopt\n\nchanged\n", &opts(&c)).unwrap_err();
    assert!(e.contains("read-only") && e.contains("decisions"), "{e}");
    assert!(wiki::page_archive(&fx.ws, "decisions/0001-adopt", "old", &opts(&c)).unwrap_err().contains("read-only"));
    // the rest of the wiki stays writable
    assert_eq!(wiki::page_get(&fx.ws, "wiki/pages/alpha").unwrap()["read_only"], false);
    // lint: business pages skip the unsourced and stale checks; other pages do not
    let v = wiki::lint_ws(&fx.ws, 100).unwrap();
    let pages = |k: &str| -> Vec<String> { v[k]["items"].as_array().unwrap().iter().map(|x| x["page"].as_str().unwrap().to_string()).collect() };
    let un = pages("unsourced_claims");
    assert!(!un.contains(&"wiki/business/plan.md".into()) && un.contains(&"wiki/pages/old.md".into()), "{un:?}");
    let stale = pages("stale");
    assert!(!stale.contains(&"wiki/business/plan.md".into()) && !stale.contains(&"decisions/0001-adopt.md".into()), "{stale:?}");
    assert!(stale.contains(&"wiki/pages/old.md".into()), "{stale:?}");
    // a new page in an area goes to the area's folder (its path, as page_dir is not set)
    let p = wiki::NewPage { title: "Drone market", body: "x", area: Some("wiki/business"), ..Default::default() };
    assert_eq!(wiki::page_create_with(&fx.ws, &p, &opts(&c)).unwrap()["path"], "wiki/business/drone-market.md");
    // dir into a read-only area is refused; an unknown area is an error
    let p = wiki::NewPage { title: "Sneak", body: "x", area: Some("decisions"), ..Default::default() };
    assert!(wiki::page_create_with(&fx.ws, &p, &opts(&c)).unwrap_err().contains("read-only"));
    let p = wiki::NewPage { title: "Lost", body: "x", area: Some("nowhere"), ..Default::default() };
    assert!(wiki::page_create_with(&fx.ws, &p, &opts(&c)).unwrap_err().contains("no wiki area"));
}

#[test]
fn a_writable_area_in_a_read_only_wiki() {
    let fx = common::fixture();
    let cfg = fx.read("seogo.toml").replace("read_only = false\nroots", "read_only = true\nroots");
    fx.write("seogo.toml", &cfg);
    add_areas(&fx, "pages = [\"wiki/**/*.md\"]", "[[wiki.areas]]\npath = \"wiki/pages\"\nread_only = false\npage_dir = \"wiki/pages/new\"\n");
    let c = common::hr();
    let w = fx.ws.config().unwrap().wiki.clone().unwrap();
    assert!(w.read_only && w.any_writable());
    let p = wiki::NewPage { title: "Fresh", body: "x", area: Some("wiki/pages"), ..Default::default() };
    assert_eq!(wiki::page_create_with(&fx.ws, &p, &opts(&c)).unwrap()["path"], "wiki/pages/new/fresh.md");
    // [wiki] page_dir (wiki/pages) is inside the writable area too
    wiki::page_create(&fx.ws, "Plain", "x", None, &opts(&c)).unwrap();
    // the raw folder is outside the area, so it follows [wiki] read_only
    assert!(wiki::ingest(&fx.ws, "Note", "x", None, &opts(&c)).unwrap_err().contains("read-only"));
}

#[test]
fn bad_areas_are_config_errors() {
    for (areas, want) in [
        ("[[wiki.areas]]\npath = \"../x\"\n", "plain relative folder"),
        ("[[wiki.areas]]\npath = \"/abs\"\n", "plain relative folder"),
        ("[[wiki.areas]]\npath = \"wiki/\"\n", "plain relative folder"),
        ("[[wiki.areas]]\npath = \"wiki/*\"\n", "plain relative folder"),
        ("[[wiki.areas]]\npath = \"a\"\n[[wiki.areas]]\npath = \"a\"\n", "duplicate"),
        ("[[wiki.areas]]\npath = \"a\"\npage_dir = \"b\"\n", "not inside"),
        ("[[wiki.areas]]\npath = \"a\"\nlint = true\n", "unknown field"),
    ] {
        let fx = common::fixture();
        add_areas(&fx, "pages = [\"wiki/**/*.md\"]", areas);
        let e = fx.ws.config().map(|_| ()).unwrap_err();
        assert!(e.contains(want), "{areas}: {e}");
    }
}

// ------------------------------------------------------------------ create with dir and frontmatter

#[test]
fn create_takes_a_subfolder_and_front_matter() {
    let fx = common::fixture();
    let c = common::hr();
    let fm: serde_json::Map<String, serde_json::Value> = serde_json::from_value(serde_json::json!({
        "status": "active", "kind": "research", "authors": ["00000049", "00000050"], "confidence": "checked", "draft": false, "rank": 3
    }))
    .unwrap();
    let p = wiki::NewPage {
        title: "Café Plan",
        body: "## Summary\n\nBody.",
        slug: Some("20261222_café_plan"),
        dir: Some("research/2026"),
        frontmatter: Some(&fm),
        ..Default::default()
    };
    let v = wiki::page_create_with(&fx.ws, &p, &opts(&c)).unwrap();
    assert_eq!(v["path"], "wiki/pages/research/2026/20261222_café_plan.md");
    let text = fx.read("wiki/pages/research/2026/20261222_café_plan.md");
    let today = seogo::util::today(0);
    assert!(
        text.starts_with(&format!(
            "---\ntitle: \"Café Plan\"\nupdated: {today}\nstatus: \"active\"\nkind: \"research\"\nauthors: [\"00000049\", \"00000050\"]\nconfidence: \"checked\"\ndraft: false\nrank: 3\n---\n\n# Café Plan\n\n## Summary"
        )),
        "{text}"
    );
    let g = wiki::page_get(&fx.ws, "wiki/pages/research/2026/20261222_café_plan").unwrap();
    assert_eq!((g["title"].as_str(), g["status"].as_str()), (Some("Café Plan"), Some("active")), "{g}");
    assert!(fx.read("wiki/index.md").contains("- [Café Plan](pages/research/2026/20261222_café_plan.md)"), "{}", fx.read("wiki/index.md"));
}

#[test]
fn create_refuses_escaping_dirs_and_bad_front_matter() {
    let fx = common::fixture();
    let c = common::hr();
    for d in ["..", "../x", "a/../../b", "/abs", "x:y", "a\\b", "./a", "a//b", "*"] {
        let p = wiki::NewPage { title: "T", body: "x", dir: Some(d), ..Default::default() };
        let e = wiki::page_create_with(&fx.ws, &p, &opts(&c)).unwrap_err();
        assert!(e.contains("plain relative folder"), "{d}: {e}");
    }
    for (fm, want) in [
        (serde_json::json!({"title": "x"}), "set by seogo"),
        (serde_json::json!({"updated": "2020-01-01"}), "set by seogo"),
        (serde_json::json!({"status": "archived"}), "wiki_page_archive"),
        (serde_json::json!({"a b": "x"}), "letters, digits"),
        (serde_json::json!({"nested": {"a": 1}}), "string, number"),
        (serde_json::json!({"list": [[1]]}), "list items"),
        (serde_json::json!({"gone": null}), "string, number"),
        (serde_json::json!({"note": "password: hunter2"}), "secret"),
    ] {
        let m: serde_json::Map<String, serde_json::Value> = serde_json::from_value(fm.clone()).unwrap();
        let p = wiki::NewPage { title: "T", body: "x", frontmatter: Some(&m), ..Default::default() };
        let e = wiki::page_create_with(&fx.ws, &p, &opts(&c)).unwrap_err();
        assert!(e.to_lowercase().contains(want), "{fm}: {e}");
    }
    // a string value with a newline stays on one line (quoted)
    let m: serde_json::Map<String, serde_json::Value> = serde_json::from_value(serde_json::json!({"note": "a\nstatus: archived"})).unwrap();
    let p = wiki::NewPage { title: "Quoted", body: "x", frontmatter: Some(&m), ..Default::default() };
    wiki::page_create_with(&fx.ws, &p, &opts(&c)).unwrap();
    assert_eq!(wiki::page_get(&fx.ws, "Quoted").unwrap()["status"], "active");
    // a folder that [wiki] pages does not cover is refused
    add_areas(&fx, "pages = [\"wiki/pages/*.md\", \"wiki/index.md\"]", "");
    let p = wiki::NewPage { title: "Deep", body: "x", dir: Some("sub"), ..Default::default() };
    assert!(wiki::page_create_with(&fx.ws, &p, &opts(&c)).unwrap_err().contains("not matched by [wiki] pages"));
    assert!(!fx.root().join("wiki/pages/sub").exists());
}

// ------------------------------------------------------------------ update: expect_sha, updated, body_only

#[test]
fn update_checks_the_hash_and_refreshes_updated() {
    let fx = common::fixture();
    let c = common::hr();
    let today = seogo::util::today(0);
    let g = wiki::page_get(&fx.ws, "Alpha").unwrap();
    let sha = g["sha256"].as_str().unwrap().to_string();
    // someone edits the page after we read it
    fx.write("wiki/pages/alpha.md", &format!("{}\nAdded by hand.\n", fx.read("wiki/pages/alpha.md")));
    let mut e = wiki::PageEdit::new("---\ntitle: Alpha\nupdated: 2026-01-01\n---\n\n# Alpha\n\nMine.\n");
    e.expect_sha = Some(&sha);
    let err = wiki::page_update_with(&fx.ws, "Alpha", &e, &opts(&c)).unwrap_err();
    let now = seogo::txn::sha256(fx.read("wiki/pages/alpha.md").as_bytes());
    assert!(err.starts_with("conflict:") && err.contains(&now), "{err}");
    let j: serde_json::Value = serde_json::from_str(&seogo::server::error_json(&err)).unwrap();
    assert_eq!(j["error"]["code"], "conflict");
    assert!(j["error"]["hint"].as_str().unwrap().contains(&format!("expect_sha={now}")), "{j}");
    assert!(fx.read("wiki/pages/alpha.md").contains("Added by hand."), "nothing written");
    // with the current hash (any case, optional sha256: prefix) it goes through and `updated` becomes today
    let upper = format!("sha256:{}", now.to_uppercase());
    e.expect_sha = Some(&upper);
    wiki::page_update_with(&fx.ws, "Alpha", &e, &opts(&c)).unwrap();
    let t = fx.read("wiki/pages/alpha.md");
    assert_eq!(t, format!("---\ntitle: Alpha\nupdated: {today}\n---\n\n# Alpha\n\nMine.\n"));
    // refresh_updated = false keeps the given date
    let mut e = wiki::PageEdit::new("---\ntitle: Alpha\nupdated: 2025-05-05\n---\n\n# Alpha\n\nTypo fix.\n");
    e.refresh_updated = false;
    wiki::page_update_with(&fx.ws, "Alpha", &e, &opts(&c)).unwrap();
    assert!(fx.read("wiki/pages/alpha.md").contains("updated: 2025-05-05"));
    // a page without front matter gets none added
    wiki::page_update(&fx.ws, "Alpha", "# Alpha\n\nBare.\n", &opts(&c)).unwrap();
    assert_eq!(fx.read("wiki/pages/alpha.md"), "# Alpha\n\nBare.\n");
}

#[test]
fn body_only_keeps_the_front_matter() {
    let fx = common::fixture();
    let c = common::hr();
    let today = seogo::util::today(0);
    fx.write("wiki/pages/beta.md", "---\ntitle: Beta\nupdated: 2000-01-01\nkind: research\nauthors: [\"0049\"]\n---\n\n# Beta\n\nOld body.\n");
    let mut e = wiki::PageEdit::new("# Beta\n\nNew body with [[Alpha]].");
    e.body_only = true;
    wiki::page_update_with(&fx.ws, "Beta", &e, &opts(&c)).unwrap();
    assert_eq!(
        fx.read("wiki/pages/beta.md"),
        format!("---\ntitle: Beta\nupdated: {today}\nkind: research\nauthors: [\"0049\"]\n---\n\n# Beta\n\nNew body with [[Alpha]].\n")
    );
    // body_only with front matter in the text is refused (it would add a second block)
    let mut e = wiki::PageEdit::new("---\ntitle: X\n---\n\nbody\n");
    e.body_only = true;
    assert!(wiki::page_update_with(&fx.ws, "Beta", &e, &opts(&c)).unwrap_err().contains("body_only"));
    // body_only on a page without front matter replaces the whole text
    fx.write("wiki/pages/gamma.md", "# Gamma\n\nold\n");
    let mut e = wiki::PageEdit::new("# Gamma\n\nnew\n");
    e.body_only = true;
    wiki::page_update_with(&fx.ws, "Gamma", &e, &opts(&c)).unwrap();
    assert_eq!(fx.read("wiki/pages/gamma.md"), "# Gamma\n\nnew\n");
}

// ------------------------------------------------------------------ one H1 per page

fn h1_count(t: &str) -> usize {
    t.lines().filter(|l| l.starts_with("# ")).count()
}

#[test]
fn create_keeps_a_body_h1_instead_of_adding_a_second() {
    let fx = common::fixture();
    let c = common::hr();
    // a body with its own H1 that differs from the title: kept, and the answer says so
    let p = wiki::NewPage { title: "Short title", body: "\n\n# The Long Heading\n\nText.", slug: Some("own-h1"), ..Default::default() };
    let v = wiki::page_create_with(&fx.ws, &p, &opts(&c)).unwrap();
    let t = fx.read("wiki/pages/own-h1.md");
    assert_eq!(h1_count(&t), 1, "{t}");
    assert!(t.contains("---\n\n# The Long Heading\n\nText.\n") && !t.contains("# Short title"), "{t}");
    assert!(t.contains("title: \"Short title\""), "{t}");
    assert_eq!(v["h1"], "The Long Heading", "{v}");
    assert!(v["notice"].as_str().unwrap().contains("The Long Heading"), "{v}");
    // the same heading as the title: no notice
    let p = wiki::NewPage { title: "Same", body: "# Same\n\nx", slug: Some("same"), ..Default::default() };
    let v = wiki::page_create_with(&fx.ws, &p, &opts(&c)).unwrap();
    assert_eq!(h1_count(&fx.read("wiki/pages/same.md")), 1);
    assert!(v.get("notice").is_none(), "{v}");
    // a body starting with an H2 (or text) still gets the title as H1
    let p = wiki::NewPage { title: "Sub", body: "## Part\n\nx", slug: Some("sub"), ..Default::default() };
    let v = wiki::page_create_with(&fx.ws, &p, &opts(&c)).unwrap();
    assert!(fx.read("wiki/pages/sub.md").contains("---\n\n# Sub\n\n## Part\n"), "{}", fx.read("wiki/pages/sub.md"));
    assert!(v.get("h1").is_none(), "{v}");
    // a dry run shows the same single-H1 text
    let p = wiki::NewPage { title: "Dry", body: "# Dry heading\n\nx", slug: Some("dry"), ..Default::default() };
    let v = wiki::page_create_with(&fx.ws, &p, &wiki::WriteOpts { caller: &c, dry_run: true, confirm: None }).unwrap();
    let d = v["files"].as_array().unwrap().iter().find(|f| f["path"] == "wiki/pages/dry.md").unwrap()["diff"].as_str().unwrap().to_string();
    assert_eq!(d.lines().filter(|l| l.starts_with("+# ")).count(), 1, "{d}");
}

#[test]
fn body_only_keeps_one_h1() {
    let fx = common::fixture();
    let c = common::hr();
    fx.write("wiki/pages/beta.md", "---\ntitle: Beta\nupdated: 2000-01-01\n---\n\n# Beta\n\nOld body.\n");
    // no H1 in the new body: the page keeps its heading
    let mut e = wiki::PageEdit::new("New body only.");
    e.body_only = true;
    let v = wiki::page_update_with(&fx.ws, "Beta", &e, &opts(&c)).unwrap();
    let t = fx.read("wiki/pages/beta.md");
    assert!(t.ends_with("---\n\n# Beta\n\nNew body only.\n"), "{t}");
    assert_eq!(v["h1"], "Beta", "{v}");
    // its own H1 replaces the old one (one H1), and a differing one is mentioned
    let mut e = wiki::PageEdit::new("# Beta Renamed\n\nText.\n");
    e.body_only = true;
    let v = wiki::page_update_with(&fx.ws, "Beta", &e, &opts(&c)).unwrap();
    let t = fx.read("wiki/pages/beta.md");
    assert_eq!(h1_count(&t), 1, "{t}");
    assert!(t.ends_with("---\n\n# Beta Renamed\n\nText.\n"), "{t}");
    assert!(v["notice"].as_str().unwrap().contains("differs"), "{v}");
}

// ------------------------------------------------------------------ move

/// "business/<Korean>/2026": real estate in Korean, written as escapes so
/// the test source stays ASCII.
const KR: &str = "\u{bd80}\u{b3d9}\u{c0b0}";

#[test]
fn move_to_a_non_ascii_folder_rewrites_links_index_log_and_history() {
    let fx = common::fixture();
    let c = common::hr();
    // a page created at the top of page_dir, then edited by seogo
    let p = wiki::NewPage {
        title: "Review",
        body: "See [Alpha](alpha.md#top), [[beta]] and [self](20261222_review.md).",
        slug: Some("20261222_review"),
        ..Default::default()
    };
    wiki::page_create_with(&fx.ws, &p, &opts(&c)).unwrap();
    fx.write(
        "wiki/pages/alpha.md",
        &format!(
            "{}\nLinks: [review](20261222_review.md) and [[wiki/pages/20261222_review]] and [[Review|the review]].\n\n```\n[keep](20261222_review.md)\n```\n",
            fx.read("wiki/pages/alpha.md")
        ),
    );
    let sha = wiki::page_get(&fx.ws, "wiki/pages/20261222_review").unwrap()["sha256"].as_str().unwrap().to_string();
    let dir = format!("business/{KR}/2026");
    let m = wiki::PageMove { dir: Some(&dir), expect_sha: Some(&sha), ..Default::default() };
    let v = wiki::page_move(&fx.ws, "wiki/pages/20261222_review", &m, &opts(&c)).unwrap();
    let new = format!("wiki/pages/business/{KR}/2026/20261222_review.md");
    assert_eq!(v["path"], new.as_str(), "{v}");
    assert_eq!(v["from"], "wiki/pages/20261222_review.md");
    assert!(!fx.root().join("wiki/pages/20261222_review.md").exists());
    // the moved page's own relative links follow it
    let t = fx.read(&new);
    assert!(t.contains("[Alpha](../../../alpha.md#top)") && t.contains("[[beta]]") && t.contains("[self](20261222_review.md)"), "{t}");
    // links to it are rewritten; code blocks and title links stay as they are
    let a = fx.read("wiki/pages/alpha.md");
    assert!(a.contains(&format!("[review](business/{KR}/2026/20261222_review.md)")), "{a}");
    assert!(a.contains(&format!("[[wiki/pages/business/{KR}/2026/20261222_review]]")), "{a}");
    assert!(a.contains("[[Review|the review]]") && a.contains("```\n[keep](20261222_review.md)\n```"), "{a}");
    // index and log
    let idx = fx.read("wiki/index.md");
    assert!(idx.contains(&format!("- [Review](pages/business/{KR}/2026/20261222_review.md)")) && !idx.contains("(pages/20261222_review.md)"), "{idx}");
    let log = fx.read("wiki/log.md");
    assert!(log.contains(&format!("move [Review](pages/business/{KR}/2026/20261222_review.md) (tester) from `wiki/pages/20261222_review.md`")), "{log}");
    assert!(log.contains(&format!("create [Review](pages/business/{KR}/2026/20261222_review.md)")), "older log lines point to the new path: {log}");
    // nothing new is broken: only the fixture's own missing page
    let lint = wiki::lint_ws(&fx.ws, 100).unwrap();
    assert_eq!(lint["broken_links"]["count"], 1, "{lint}");
    // the page resolves by its new path, keeps its backlinks, and its history goes back through the move
    let g = wiki::page_get(&fx.ws, &new).unwrap();
    assert!(g["backlinks"].as_array().unwrap().iter().any(|b| b == "wiki/pages/alpha.md"), "{g}");
    let h = wiki::history(&fx.ws, &new).unwrap();
    let tools: Vec<&str> = h["changes_by_seogo"].as_array().unwrap().iter().map(|x| x["tool"].as_str().unwrap()).collect();
    assert_eq!(tools, vec!["wiki_page_create", "wiki_page_move"], "{h}");
    assert_eq!(h["changes_by_seogo"][1]["from"], "wiki/pages/20261222_review.md");
    assert_eq!(h["changes_by_seogo"][1]["room"], "HR");
    assert_eq!(h["paths"], serde_json::json!([new, "wiki/pages/20261222_review.md"]));
    // and it can move again, back to the top with a new file name
    let m = wiki::PageMove { slug: Some("review"), ..Default::default() };
    let v = wiki::page_move(&fx.ws, &new, &m, &opts(&c)).unwrap();
    assert_eq!(v["path"], "wiki/pages/review.md");
    let a = fx.read("wiki/pages/alpha.md");
    assert!(a.contains("[review](review.md)") && a.contains("[[wiki/pages/review]]"), "{a}");
    assert_eq!(wiki::history(&fx.ws, "wiki/pages/review").unwrap()["changes_by_seogo"].as_array().unwrap().len(), 3);
}

#[test]
fn move_renames_stem_links_and_refuses_bad_moves() {
    let fx = common::fixture();
    let c = common::hr();
    let o = opts(&c);
    // alpha links to beta by its file name: a new slug rewrites it
    let m = wiki::PageMove { slug: Some("beta-two"), dir: Some("archive"), ..Default::default() };
    wiki::page_move(&fx.ws, "wiki/pages/beta", &m, &o).unwrap();
    assert!(fx.read("wiki/pages/alpha.md").contains("See [[beta-two]] and"), "{}", fx.read("wiki/pages/alpha.md"));
    assert!(fx.read("wiki/pages/archive/beta-two.md").contains("Back to [[Alpha]]"));
    // refusals change nothing
    let before = fx.read("wiki/pages/gamma.md");
    let none = wiki::PageMove::default();
    assert!(wiki::page_move(&fx.ws, "Gamma", &none, &o).unwrap_err().contains("give dir"));
    let m = wiki::PageMove { dir: Some("x"), expect_sha: Some("00"), ..Default::default() };
    assert!(wiki::page_move(&fx.ws, "Gamma", &m, &o).unwrap_err().starts_with("conflict:"));
    let m = wiki::PageMove { dir: Some("../out"), ..Default::default() };
    assert!(wiki::page_move(&fx.ws, "Gamma", &m, &o).unwrap_err().contains("plain relative folder"));
    let m = wiki::PageMove { slug: Some("alpha"), ..Default::default() };
    assert!(wiki::page_move(&fx.ws, "Gamma", &m, &o).unwrap_err().contains("already exists"));
    let m = wiki::PageMove { slug: Some("gamma"), ..Default::default() };
    assert!(wiki::page_move(&fx.ws, "Gamma", &m, &o).unwrap_err().contains("already there"));
    let m = wiki::PageMove { slug: Some("GAMMA"), ..Default::default() };
    assert!(wiki::page_move(&fx.ws, "Gamma", &m, &o).unwrap_err().contains("letter case"));
    let m = wiki::PageMove { dir: Some("y"), ..Default::default() };
    assert!(wiki::page_move(&fx.ws, "wiki/index", &m, &o).is_err());
    assert_eq!(fx.read("wiki/pages/gamma.md"), before);
    // a dry run writes nothing
    let m = wiki::PageMove { dir: Some("z"), ..Default::default() };
    let v = wiki::page_move(&fx.ws, "Gamma", &m, &wiki::WriteOpts { caller: &c, dry_run: true, confirm: None }).unwrap();
    assert_eq!(v["dry_run"], true);
    assert!(fx.root().join("wiki/pages/gamma.md").exists() && !fx.root().join("wiki/pages/z").exists());
}

/// The dry run of a write: (added, removed, diff) of one file.
fn summary(v: &serde_json::Value, path: &str) -> (u64, u64, String) {
    let f = v["files"].as_array().unwrap().iter().find(|f| f["path"] == path).unwrap_or_else(|| panic!("{path} is not in {v}"));
    (f["added_lines"].as_u64().unwrap(), f["removed_lines"].as_u64().unwrap(), f["diff"].as_str().unwrap().to_string())
}

/// A page that moves from the start of a long index to its end changes two
/// lines of it; the lines between them are neither added nor removed.
#[test]
fn dry_run_counts_only_the_index_lines_that_change() {
    let fx = common::fixture();
    let c = common::hr();
    let pad = "long title ".repeat(12);
    for i in 0..150 {
        fx.write(&format!("wiki/pages/m{i:03}.md"), &format!("---\ntitle: Page {i:03} {pad}\nstatus: active\n---\n\n# Page {i:03}\n"));
    }
    wiki::page_create(&fx.ws, "First", "x", Some("a-first"), &opts(&c)).unwrap();
    let before = fx.read("wiki/index.md");
    assert!(before.lines().count() > 150 && before.len() > 20000, "{}", before.len());
    let m = wiki::PageMove { dir: Some("z"), ..Default::default() };
    let dry = wiki::WriteOpts { caller: &c, dry_run: true, confirm: None };
    let v = wiki::page_move(&fx.ws, "wiki/pages/a-first", &m, &dry).unwrap();
    let (added, removed, diff) = summary(&v, "wiki/index.md");
    assert_eq!((added, removed), (1, 1), "{diff}");
    assert!(diff.contains("\n-- [First](pages/a-first.md)\n") && diff.contains("\n+- [First](pages/z/a-first.md)\n"), "{diff}");
    assert!(!diff.contains("diff truncated"), "{diff}");
    // the write does what the dry run said
    wiki::page_move(&fx.ws, "wiki/pages/a-first", &m, &opts(&c)).unwrap();
    let after = fx.read("wiki/index.md");
    assert_eq!(before.lines().filter(|l| !after.contains(l)).count(), 1);
    assert_eq!(after.lines().filter(|l| !before.contains(l)).count(), 1);
}

/// The counts are those of the whole change, also when the diff is cut short.
#[test]
fn dry_run_counts_do_not_stop_where_the_diff_is_cut() {
    let fx = common::fixture();
    let c = common::hr();
    let dry = wiki::WriteOpts { caller: &c, dry_run: true, confirm: None };
    let old: String = (0..1500).map(|i| format!("- an old line with number {i}\n")).collect();
    let new: String = (0..1200).map(|i| format!("- a new line with number {i}\n")).collect();
    let v = wiki::page_create(&fx.ws, "Long", &old, Some("long"), &dry).unwrap();
    let (added, removed, diff) = summary(&v, "wiki/pages/long.md");
    assert!(added > 1500 && removed == 0 && diff.ends_with("(diff truncated)\n"), "+{added} -{removed}");
    wiki::page_create(&fx.ws, "Long", &old, Some("long"), &opts(&c)).unwrap();
    let e = wiki::PageEdit::new(&new);
    let v = wiki::page_update_with(&fx.ws, "wiki/pages/long", &e, &dry).unwrap();
    let (added, removed, diff) = summary(&v, "wiki/pages/long.md");
    assert!((1190..1210).contains(&added) && (1500..1510).contains(&removed), "+{added} -{removed}");
    assert!(diff.ends_with("(diff truncated)\n"));
}

#[test]
fn move_honours_read_only_areas() {
    let fx = common::fixture();
    let c = common::hr();
    let o = opts(&c);
    fx.write("wiki/locked/note.md", "---\ntitle: Note\n---\n\n# Note\n\nSee [gamma](../pages/gamma.md).\n");
    fx.write("wiki/pages/delta.md", "# Delta\n\nx\n");
    add_areas(
        &fx,
        "pages = [\"wiki/**/*.md\"]",
        &format!("[[wiki.areas]]\npath = \"wiki/locked\"\nread_only = true\n\n[[wiki.areas]]\npath = \"wiki/{KR}\"\n"),
    );
    // out of, or into, a read-only area: refused
    let m = wiki::PageMove { dir: Some("x"), ..Default::default() };
    assert!(wiki::page_move(&fx.ws, "wiki/locked/note", &m, &o).unwrap_err().contains("read-only"));
    let m = wiki::PageMove { area: Some("wiki/locked"), ..Default::default() };
    assert!(wiki::page_move(&fx.ws, "Delta", &m, &o).unwrap_err().contains("read-only"));
    assert!(!fx.root().join("wiki/locked/delta.md").exists());
    // a read-only page that links to the moved page is left as it is and named
    let m = wiki::PageMove { area: Some(&format!("wiki/{KR}")), ..Default::default() };
    let v = wiki::page_move(&fx.ws, "Gamma", &m, &o).unwrap();
    assert_eq!(v["path"], format!("wiki/{KR}/gamma.md").as_str(), "{v}");
    assert_eq!(v["links_not_updated"], serde_json::json!(["wiki/locked/note.md"]), "{v}");
    assert!(fx.read("wiki/locked/note.md").contains("(../pages/gamma.md)"));
}

/// A folder the wiki settings name but nobody made: a warning, never an error.
#[test]
fn check_warns_about_wiki_folders_that_do_not_exist() {
    let fx = common::fixture();
    let about = |ws: &Workspace| -> Vec<String> {
        let c = tools::check(ws).unwrap();
        assert_eq!(c["ok"], true, "{c}");
        c["warnings"].as_array().unwrap().iter().filter_map(|w| w.as_str()).filter(|w| w.contains("does not exist")).map(String::from).collect()
    };
    std::fs::create_dir_all(fx.root().join("wiki/raw")).unwrap();
    assert_eq!(about(&fx.ws), Vec::<String>::new());
    add_areas(
        &fx,
        "pages = [\"wiki/**/*.md\", \"decisons/*.md\"]",
        "[[wiki.areas]]\npath = \"decisons\"\nread_only = true\n\n[[wiki.areas]]\npath = \"wiki/pages\"\npage_dir = \"wiki/pages/new\"\n",
    );
    let w = about(&Workspace::open(fx.root(), None).unwrap());
    assert_eq!(w.len(), 2, "{w:?}");
    assert!(w[0].starts_with("wiki.pages \"decisons/*.md\", wiki.areas path: the folder \"decisons\""), "{w:?}");
    assert!(w[1].starts_with("wiki.areas page_dir: the folder \"wiki/pages/new\""), "{w:?}");
    std::fs::create_dir_all(fx.root().join("decisons")).unwrap();
    std::fs::create_dir_all(fx.root().join("wiki/pages/new")).unwrap();
    assert_eq!(about(&Workspace::open(fx.root(), None).unwrap()), Vec::<String>::new());
}

/// A log line says when and who, whatever the name is; older lines stay as they
/// are, and both kinds follow a page that moves.
#[test]
fn log_lines_say_when_and_who() {
    let fx = common::fixture();
    let old = "- 2026-01-05 create [Alpha](pages/alpha.md)\n- 2026-01-06 move [Beta](pages/beta.md) from `wiki/pages/b.md` (by tester, room HR)\n";
    fx.write("wiki/log.md", &format!("# Log\n\n{old}"));
    let by = |actor: &str| seogo::perms::Caller { actor: actor.into(), ..common::hr() };
    // 26 hours apart, so that one is another day and hour than UTC whenever this runs
    let offset = |h: i32| {
        fx.write("seogo.toml", &regex::Regex::new("utc_offset_hours = -?[0-9]+").unwrap().replace(&fx.read("seogo.toml"), format!("utc_offset_hours = {h}")))
    };
    let new = regex::Regex::new("^- ([0-9]{4}-[0-9]{2}-[0-9]{2} [0-9]{2}:[0-9]{2}) (.*)$").unwrap();
    let last = || {
        let log = fx.read("wiki/log.md");
        let c = new.captures(log.lines().last().unwrap()).unwrap_or_else(|| panic!("{log}"));
        (c[1].to_string(), c[2].to_string())
    };
    offset(-12);
    wiki::page_create(&fx.ws, "Psi", "One.", Some("psi"), &opts(&by("tester"))).unwrap();
    let west = last();
    assert_eq!(west.1, "create [Psi](pages/psi.md) (tester)");
    offset(14);
    // 61 Korean letters, each of two parts; and 60 of them in one part each
    let letters = "\u{ac00}".repeat(60);
    let (long, cut, whole) = ("\u{1100}\u{1161}".repeat(61), format!(" ({letters}\u{2026})"), format!(" ({})", "\u{ac00}".repeat(30)));
    for (i, (actor, shown)) in [
        ("", ""),
        (" \n ", ""),
        ("Kim (PC A)", " (Kim (PC A))"),
        ("a](b)\r\n- [c`<!--", " (a (b) - c !--)"),
        ("\u{d55c}\u{ae00}", " (\u{d55c}\u{ae00})"),
        (long.as_str(), cut.as_str()),
        (&long[..180], whole.as_str()),
    ]
    .into_iter()
    .enumerate()
    {
        let n = fx.read("wiki/log.md").lines().count();
        wiki::page_update(&fx.ws, "psi", &format!("# Psi\n\nText {i}.\n"), &opts(&by(actor))).unwrap();
        assert_eq!((last().1, fx.read("wiki/log.md").lines().count()), (format!("update [Psi](pages/psi.md){shown}"), n + 1));
    }
    assert!(last().0[..13] > west.0[..13], "{west:?} {:?}", last());
    assert!(fx.read("wiki/log.md").contains(old), "older lines stay");
    // the code of a dry run holds for the write some minutes (here: hours, of one
    // day) later, also right after another write to the log and to the same page
    let (h, later) = if (seogo::util::now_secs() / 3600) % 24 < 12 { (3, 7) } else { (-7, -3) };
    offset(h);
    wiki::page_update(&fx.ws, "gamma", "# Gamma\n\nOne.\n", &opts(&by("tester"))).unwrap();
    let before = fx.read("wiki/log.md");
    let code = |h: i32, actor: &str, what: &str| {
        offset(h);
        let who = by(actor);
        let o = wiki::WriteOpts { caller: &who, dry_run: true, confirm: None };
        let r = match what {
            "move" => wiki::page_move(&fx.ws, "gamma", &wiki::PageMove { dir: Some("moved"), ..Default::default() }, &o),
            "update" => wiki::page_update(&fx.ws, "gamma", "# Gamma\n\nTwo.\n", &o),
            reason => wiki::page_archive(&fx.ws, "gamma", reason, &o),
        };
        r.unwrap()["confirm"].as_str().unwrap().to_string()
    };
    for what in ["old", "update", "move"] {
        assert_eq!(code(h, "tester", what), code(later, "tester", what), "{what}");
    }
    // who moves a page is in the code, as before
    assert_ne!(code(h, "tester", "move"), code(h, "other", "move"));
    assert_eq!(code(h, "tester", "old"), code(h, "other", "old"));
    let room = |room: &str| {
        let who = seogo::perms::Caller { room: room.into(), ..by("tester") };
        let o = wiki::WriteOpts { caller: &who, dry_run: true, confirm: None };
        wiki::page_move(&fx.ws, "gamma", &wiki::PageMove { dir: Some("moved"), ..Default::default() }, &o).unwrap()["confirm"].clone()
    };
    assert_ne!(room("HR"), room("DEV"));
    // which page it is, also when its text stays as it is
    let as_it_is = |slug: &str| {
        let text = fx.read(&format!("wiki/pages/{slug}.md"));
        let who = by("tester");
        let r = wiki::page_update(&fx.ws, slug, &text, &wiki::WriteOpts { caller: &who, dry_run: true, confirm: None }).unwrap();
        assert_eq!(r["files"].as_array().unwrap().len(), 1, "{r}");
        r["confirm"].clone()
    };
    assert_ne!(as_it_is("beta"), as_it_is("gamma"));
    assert_eq!(fx.read("wiki/log.md"), before);
    wiki::page_archive(&fx.ws, "gamma", "old", &opts(&by("tester"))).unwrap();
    assert_eq!(last().1, "archive [Gamma](pages/gamma.md) (tester): old");
    for slug in ["alpha", "psi"] {
        wiki::page_move(&fx.ws, slug, &wiki::PageMove { dir: Some("moved"), ..Default::default() }, &opts(&by("tester"))).unwrap();
        assert_eq!(last().1.split(' ').next_back().unwrap(), format!("`wiki/pages/{slug}.md`"));
    }
    let log = fx.read("wiki/log.md");
    assert!(log.contains("- 2026-01-05 create [Alpha](pages/moved/alpha.md)\n") && !log.contains("(pages/psi.md)"), "{log}");
    // the time is not a claim that another page can contradict
    let at = last().0;
    fx.write("wiki/pages/times.md", &format!("# Times\n\n- {}:59 something else 1\n", &at[..13]));
    let lint = wiki::lint_ws(&fx.ws, 100).unwrap();
    assert!(!lint["contradiction_candidates"].to_string().contains("log.md"), "{lint}");
    assert!(!lint["broken_links"].to_string().contains("log.md"), "{lint}");
}

/// The index is a page somebody may have written before seogo came. It is not
/// replaced by a list; the answer and `check` say so.
#[test]
fn an_index_that_a_person_wrote_stays() {
    let fx = common::fixture();
    let c = common::hr();
    let o = wiki::WriteOpts { caller: &c, dry_run: false, confirm: None };
    let mine = "# Welcome\n\nRead [Alpha](pages/alpha.md) first.\n";
    fx.write("wiki/index.md", mine);
    let warned = || seogo::tools::check(&fx.ws).unwrap()["warnings"].to_string().contains("wiki/index.md was not made by seogo");
    let r = wiki::page_create(&fx.ws, "Zeta", "# Another\n\nText.", None, &o).unwrap();
    assert_eq!(fx.read("wiki/index.md"), mine);
    let n = r["notice"].as_str().unwrap();
    assert!(n.contains("wiki/index.md was not made by seogo") && n.contains("its own H1"), "{r}");
    assert!(warned());
    // its links follow a page that moves, as in any other page
    wiki::page_move(&fx.ws, "Alpha", &wiki::PageMove { slug: Some("first"), ..Default::default() }, &o).unwrap();
    assert_eq!(fx.read("wiki/index.md"), mine.replace("alpha.md", "first.md"));
    // without a file, or with an empty one, seogo makes it
    for empty in [true, false] {
        if empty {
            fx.write("wiki/index.md", "\n")
        } else {
            std::fs::remove_file(fx.root().join("wiki/index.md")).unwrap()
        }
        fx.ws.invalidate();
        let r = wiki::page_create(&fx.ws, if empty { "Delta" } else { "Epsilon" }, "Text.", None, &o).unwrap();
        assert!(r["notice"].is_null() && fx.read("wiki/index.md").contains("(pages/gamma.md)"), "{r}");
    }
    assert!(!warned());
}
