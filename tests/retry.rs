//! A call that timed out at the client may still be written; repeating it
//! must not add things twice.
mod common;
use seogo::{store::Workspace, tools, wiki};
use std::sync::{Arc, Barrier};

/// Eight adds of one text at once, each with its own workspace as separate
/// processes have: one entry.
#[test]
fn the_same_memory_added_at_once_is_stored_once() {
    let fx = common::fixture();
    for round in 0..5 {
        let text = format!("Plays chess {round}.");
        let gate = Arc::new(Barrier::new(8));
        let all: Vec<_> = (0..8)
            .map(|_| {
                let (gate, root, text) = (gate.clone(), fx.root().to_path_buf(), text.clone());
                std::thread::spawn(move || {
                    let ws = Workspace::open(&root, None).unwrap();
                    ws.snapshot().unwrap();
                    gate.wait();
                    let v = tools::memory_add(&ws, tools::NewMemory { owner: "0001", text: &text, source: "test", ..Default::default() }).unwrap();
                    v.get("duplicate").is_none()
                })
            })
            .collect();
        let stored = all.into_iter().map(|t| t.join().unwrap()).filter(|new| *new).count();
        assert_eq!(stored, 1, "round {round}");
    }
}

#[test]
fn repeating_a_page_update_changes_nothing() {
    let fx = common::fixture();
    let ws = &fx.ws;
    let c = common::hr();
    let o = wiki::WriteOpts { caller: &c, dry_run: false, confirm: None };
    let id = "wiki/pages/topic-a.md";
    wiki::page_create(ws, "Topic A", "Text.", None, &o).unwrap();
    let sha = wiki::page_get(ws, id).unwrap()["sha256"].as_str().unwrap().to_string();
    let edit = |text| wiki::PageEdit { expect_sha: Some(&sha), ..wiki::PageEdit::new(text) };
    let mine = "---\ntitle: Topic A\n---\n\n# Topic A\n\nMine.\n";
    let r = wiki::page_update_with(ws, id, &edit(mine), &o).unwrap();
    assert!(r.get("unchanged").is_none(), "{r}");
    let (page, log) = (fx.read(id), fx.read("wiki/log.md"));
    // the retry, with the sha256 read before the first call
    let r = wiki::page_update_with(ws, id, &edit(mine), &o).unwrap();
    assert_eq!((r["ok"].as_bool(), r["unchanged"].as_bool()), (Some(true), Some(true)), "{r}");
    assert_eq!((fx.read(id), fx.read("wiki/log.md")), (page, log));
    // someone else changed the page meanwhile: a conflict, nothing lost
    fx.write(id, "# Topic A\n\nMine.\n\nTheirs.\n");
    let e = wiki::page_update_with(ws, id, &edit(mine), &o).unwrap_err();
    assert!(e.starts_with("conflict:"), "{e}");
    assert!(fx.read(id).contains("Theirs."));
}

/// The record of a number cannot be cleared after an error: the answer says that the
/// number is used up.
#[cfg(debug_assertions)]
#[test]
fn a_number_that_stays_used_is_named() {
    use seogo::requests::{Request, Start, start};
    let fx = common::fixture();
    for (n, is_error, text, says) in [
        (0, true, "it did not work", "it did not work\nnothing was written, but this request_id"),
        (1, true, r#"{"error": {"code": "x"}}"#, "request_id_note"),
        (2, false, r#"{"confirmation_required": "y"}"#, "request_id_note"),
    ] {
        for fails in [true, false] {
            let r = Request::new(&format!("request-{n}-{fails}"), "test_write", &Default::default()).unwrap();
            let Start::Run(ticket) = start(&fx.ws, &r).unwrap() else { panic!("not new") };
            if fails {
                seogo::txn::fault::set("request_clear");
            }
            let answer = ticket.finish(is_error, text);
            assert_eq!(answer.contains(says), fails, "{answer}");
        }
    }
}
