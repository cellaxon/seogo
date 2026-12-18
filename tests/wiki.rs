//! Wiki layer: links, backlinks, lint, page writes, index and log.
mod common;
use seogo::wiki;

#[test]
fn lint_finds_problems() {
    let fx = common::fixture();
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
    assert!(fx.read(r["raw_path"].as_str().unwrap()).contains("source: https://example.com"));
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
