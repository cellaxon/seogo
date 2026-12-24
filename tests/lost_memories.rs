//! Memories whose owner is not there any more: stored, and shown by no bundle.
//! The check says so; it is a warning, so nothing is held up by it.
mod common;
use common::Fx;
use seogo::store::Workspace;
use seogo::{memory, setup, tools, write};
use serde_json::Value;

const TOPICS: &str = "\n[[types]]\nname = \"topic\"\n[[types.sources]]\nkind = \"files\"\npattern = \"topics/*.md\"\nid = { from = \"stem\" }\n";

/// The team fixture where topics own memories too. `edit` changes the config.
fn fx(edit: impl Fn(String) -> String) -> Fx {
    let fx = common::fixture();
    fx.write("topics/glass.md", "# Glass\n");
    let cfg = fx.read("seogo.toml").replacen("owner_types = [\"person\"]\nallowed_tags", "owner_types = [\"person\", \"topic\"]\nallowed_tags", 1);
    let cfg = cfg.replacen("[write]\nenabled = true\n", "[write]\nenabled = true\npurge = [\"topic\"]\n", 1);
    fx.write("seogo.toml", &edit(cfg + TOPICS));
    reopen(fx)
}

fn reopen(fx: Fx) -> Fx {
    let ws = Workspace::open(fx.root(), None).unwrap();
    Fx { ws, ..fx }
}

fn sqlite(c: String) -> String {
    c.replacen("backend = \"markdown\"\npath = \"memories\"", "backend = \"sqlite\"\npath = \"memory.db\"", 1)
}

fn add(ws: &Workspace, owner: &str, text: &str) -> String {
    let v = tools::memory_add(ws, tools::NewMemory { owner, text, source: "test", ..Default::default() }).unwrap();
    v["item"]["id"].as_str().unwrap().to_string()
}

/// The warning, if any. The check passes all the same, and `doctor` agrees.
fn lost(ws: &Workspace) -> Option<String> {
    let v = tools::check(ws).unwrap();
    assert_eq!(v["ok"], true, "{v}");
    let w = v["lost_memories"].as_str().map(String::from);
    assert_eq!(v["warnings"].as_array().unwrap().iter().filter(|x| x.as_str() == w.as_deref()).count(), usize::from(w.is_some()), "{v}");
    let d = setup::doctor(ws);
    let item = d["items"].as_array().unwrap().iter().find(|i| i["check"] == "memory owners").cloned();
    assert_eq!(item.map(|i| i.to_string().contains("\"warn\"")), w.as_ref().map(|_| true), "{d}");
    w
}

fn renamed(fx: Fx) {
    let kept = add(&fx.ws, "glass", "Melts at a high heat.");
    let old = add(&fx.ws, "glass", "Not true.");
    tools::memory_forget(&fx.ws, &old, "wrong", false, None).unwrap();
    assert_eq!(lost(&fx.ws), None);
    let (from, to) = (fx.root().join("topics/glass.md"), fx.root().join("topics/window.md"));
    std::fs::rename(&from, &to).unwrap();
    let fx = reopen(fx);
    let w = lost(&fx.ws).unwrap();
    assert!(w.contains("1 active entry has") && w.contains(&format!("\"glass\" (1: {kept})")) && !w.contains(&old), "{w}");
    // the old id brings it back
    std::fs::rename(&to, &from).unwrap();
    let fx = reopen(fx);
    assert_eq!(lost(&fx.ws), None);
    // or the entry moves, as the warning says
    std::fs::rename(&from, &to).unwrap();
    let fx = reopen(fx);
    add(&fx.ws, "window", "Melts at a high heat.");
    tools::memory_forget(&fx.ws, &kept, "moved to window", false, None).unwrap();
    assert_eq!(lost(&fx.ws), None);
}

#[test]
fn an_owner_with_a_new_id() {
    renamed(fx(|c| c));
}

#[test]
fn the_same_with_sqlite() {
    let fx = fx(sqlite);
    assert!(fx.read("seogo.toml").contains("\"sqlite\""));
    renamed(fx);
}

#[test]
fn a_type_that_may_not_own_memories_any_more() {
    let fx = fx(|c| c);
    add(&fx.ws, "glass", "Melts at a high heat.");
    fx.write("seogo.toml", &fx.read("seogo.toml").replacen("[\"person\", \"topic\"]", "[\"person\"]", 1));
    let w = lost(&reopen(fx).ws).unwrap();
    assert!(w.contains("\"glass\", a topic whose type is not in memory.owner_types"), "{w}");
}

#[test]
fn a_purged_owner_counts_and_one_who_left_does_not() {
    let fx = fx(|c| c);
    let left = fx.ws.snapshot().unwrap().graph.of_type("person").find(|(_, n)| n.get_str("status") == "left").map(|(_, n)| n.id.clone()).unwrap();
    add(&fx.ws, &left, "Kept the keys.");
    assert_eq!(lost(&fx.ws), None);
    let id = add(&fx.ws, "glass", "Melts at a high heat.");
    let caller = common::hr();
    let o = write::Opts { caller: &caller, tool: "node_end", dry_run: false, confirm: None, date: None };
    write::node_delete(&fx.ws, "glass", Some("topic"), "not needed", true, &o).unwrap();
    assert!(lost(&fx.ws).unwrap().contains(&id));
    tools::memory_forget(&fx.ws, &id, "its topic is gone", false, None).unwrap();
    assert_eq!(lost(&fx.ws), None);
}

/// The earlier layout, one file per owner; and a long list is counted, not
/// shown whole.
#[test]
fn files_of_the_earlier_layout_and_many_owners() {
    let fx = fx(|c| c);
    let store = memory::markdown::MarkdownStore::open(&fx.root().join("memories"), "Active", "Archived").unwrap();
    let item = |owner: &str, n: usize| memory::MemoryItem {
        id: format!("m20260101-{n:08}"),
        owner: owner.into(),
        text: format!("Fact {n}."),
        tags: vec![],
        date: "2026-01-01".into(),
        created: "2026-01-01T00:00:00.000Z".into(),
        updated: "2026-01-01T00:00:00.000Z".into(),
        status: if n % 10 == 9 { "archived" } else { "active" }.into(),
        source: "import".into(),
        reason: String::new(),
        expires: String::new(),
    };
    for o in 0..7 {
        let owner = format!("gone{o}");
        let items: Vec<_> = (0..10).map(|n| item(&owner, o * 10 + n)).collect();
        fx.write(&format!("memories/{owner}.md"), &store.render(&owner, &items));
    }
    let w = lost(&reopen(fx).ws).unwrap();
    assert!(w.contains("63 active entries") && w.contains("(9: m20260101-00000000, m20260101-00000001, m20260101-00000002 and 6 more)"), "{w}");
    assert!(w.contains("\"gone4\"") && !w.contains("\"gone5\"") && w.contains(" and 2 more. Give"), "{w}");
}

/// A workspace without the fault, and one without a memory store, say nothing.
#[test]
fn no_warning_without_a_reason() {
    assert_eq!(lost(&fx(|c| c).ws), None);
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("seogo.toml"), "schema_version = 1\n").unwrap();
    let v: Value = tools::check(&Workspace::open(d.path(), None).unwrap()).unwrap();
    assert!(v["lost_memories"].is_null(), "{v}");
}
