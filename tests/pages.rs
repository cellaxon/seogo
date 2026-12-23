//! What is kept of a page apart from its text, and dropped when nobody asks,
//! never shows in an answer.
mod common;
use common::Fx;
use seogo::page::Page;
use seogo::store::Workspace;
use seogo::{tools, wiki};
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;

/// Every answer that is made from texts.
fn answers(ws: &Workspace) -> Vec<String> {
    let mut out = Vec::new();
    for text in ["the", "alpha", "BETA", "ops", "tea", "links to"] {
        out.push(tools::search(ws, text, None, None, 50).unwrap().to_string());
    }
    out.push(wiki::lint_ws(ws, 100).unwrap().to_string());
    let list = wiki::page_list(ws, None).unwrap();
    for p in list["pages"].as_array().unwrap() {
        out.push(wiki::page_get(ws, p["path"].as_str().unwrap()).unwrap().to_string());
    }
    out.push(list.to_string());
    let s = ws.snapshot().unwrap();
    for n in &s.graph.nodes {
        let docs: Vec<Value> = n.docs.iter().map(|d| d.name.clone().into()).collect();
        let names: Vec<String> = docs.iter().map(|d| d.as_str().unwrap().to_string()).collect();
        out.push(tools::get(ws, &n.id, Some(&n.ty), &[], &names).unwrap().to_string());
        out.push(tools::related(ws, &n.id, Some(&n.ty), None, 1).unwrap().to_string());
        if n.ty == "room" {
            out.push(tools::bundle(ws, "room", &n.id, &[], &[]).unwrap());
        }
    }
    out
}

fn page(ws: &Workspace, path: &str) -> Arc<Page> {
    let s = ws.snapshot().unwrap();
    s.graph.nodes.iter().flat_map(|n| &n.docs).find(|d| d.path == path).unwrap().page.clone()
}

fn fixture() -> Fx {
    let fx = common::fixture();
    fx.write(
        "wiki/pages/linked.md",
        "---\ntitle: Linked\nupdated: 2026-01-02\n---\n\n# Other title\n\nThe [Alpha](alpha.md#part), [[beta]] and [gone](gone.md).\nPrice: 12%\n",
    );
    fx.write("wiki/pages/price.md", "# Pr\u{e9}cis\n\nPrice: 15%\nSee HTTPS://EXAMPLE.ORG\n");
    fx
}

#[test]
fn answers_are_the_same_after_letting_go() {
    let fx = fixture();
    let ws = Workspace::open(fx.root(), None).unwrap();
    let first = answers(&ws);
    assert!(first.iter().any(|a| a.contains("gone.md")), "the broken link is in the lint");
    assert_eq!(ws.let_go(Duration::from_secs(3600)), 0, "just used");
    let wiki = |ws: &Workspace| -> usize {
        ws.snapshot().unwrap().graph.nodes.iter().flat_map(|n| &n.docs).filter(|d| d.path.starts_with("wiki/")).map(|d| d.page.bytes()).sum()
    };
    assert!(ws.let_go(Duration::ZERO) > 2 * wiki(&ws), "texts of pages, and all in lower case");
    assert_eq!(ws.let_go(Duration::ZERO), 0, "nothing is left");
    // a load, and the check before a write, need no text of another page
    fx.write("people.jsonl", &(fx.read("people.jsonl") + "\n"));
    ws.snapshot().unwrap();
    wiki::page_update(
        &ws,
        "linked",
        "# Linked\n\n[Alpha](alpha.md) and [[beta]].\n",
        &wiki::WriteOpts { caller: &common::hr(), dry_run: false, confirm: None },
    )
    .unwrap();
    assert!(ws.let_go(Duration::ZERO) < wiki(&ws) / 2, "only the pages that were written");
    let first = answers(&Workspace::open(fx.root(), None).unwrap());
    ws.let_go(Duration::ZERO);
    assert_eq!(answers(&ws), first);
    assert_eq!(answers(&Workspace::open(fx.root(), None).unwrap()), first);
}

/// The watcher has not reported a change yet, and the text is not in memory.
#[test]
fn a_page_changed_since_the_load_is_read_as_it_is_now() {
    let fx = fixture();
    let ws = Workspace::open(fx.root(), None).unwrap();
    let (alpha, gamma) = (page(&ws, "wiki/pages/alpha.md"), page(&ws, "wiki/pages/gamma.md"));
    let old = alpha.text();
    ws.let_go(Duration::ZERO);
    fx.write("wiki/pages/alpha.md", "# Alpha\n\nBy hand, Quokka.\n");
    std::fs::remove_file(fx.root().join("wiki/pages/gamma.md")).unwrap();
    assert_eq!((&*alpha.text(), &*alpha.lower()), ("# Alpha\n\nBy hand, Quokka.\n", "# alpha\n\nby hand, quokka.\n"));
    assert_eq!(gamma.read(), None);
    // it is still the page that was loaded
    assert_eq!(alpha.sha256(), seogo::txn::sha256(old.as_bytes()));
    fx.write("wiki/pages/alpha.md", &old);
    assert_eq!((alpha.text(), &*alpha.lower()), (old.clone(), &*old.to_lowercase()));
}

/// A load takes over the unchanged pages with all that is known of them.
#[test]
fn an_unchanged_page_is_not_looked_at_again() {
    let fx = fixture();
    common::age_files(fx.root());
    let ws = Workspace::open(fx.root(), None).unwrap();
    let (alpha, linked) = (page(&ws, "wiki/pages/alpha.md"), page(&ws, "wiki/pages/linked.md"));
    ws.let_go(Duration::ZERO);
    fx.write("wiki/pages/linked.md", "# Linked\n\nNothing now, quokka.\n");
    assert!(tools::search(&ws, "quokka", None, None, 5).unwrap().to_string().contains("linked"));
    assert!(Arc::ptr_eq(&alpha, &page(&ws, "wiki/pages/alpha.md")));
    assert!(!Arc::ptr_eq(&linked, &page(&ws, "wiki/pages/linked.md")));
    assert_eq!(wiki::page_get(&ws, "linked").unwrap()["links"], serde_json::json!([]));
    assert_eq!(answers(&ws), answers(&Workspace::open(fx.root(), None).unwrap()));
}
