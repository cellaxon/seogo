//! Memory store: the same behaviour on both backends, migrate and import.
mod common;
use seogo::config::MemoryConfig;
use seogo::fail::Kind;
use seogo::memory::{self, Change, ListFilter, MemoryItem, MemoryService};
use seogo::migrate;
use std::path::Path;

fn cfg(read_only: bool) -> MemoryConfig {
    toml::from_str(&format!("backend = \"markdown\"\npath = \"m\"\nread_only = {read_only}\nowner_types = [\"person\"]\nallowed_tags = [\"history\", \"decisions\"]\nmax_chars = 200")).unwrap()
}

fn svc(kind: &str, dir: &Path, read_only: bool) -> MemoryService {
    let path = if kind == "sqlite" { dir.join("m.db") } else { dir.join("m") };
    MemoryService::new(memory::open(kind, &path).unwrap(), &cfg(read_only), 0, false).unwrap()
}

fn spec(kind: &str, dir: &Path) -> String {
    let p = if kind == "sqlite" { dir.join("m.db") } else { dir.join("m") };
    format!("{kind}:{}", p.display())
}

fn suite(kind: &str) {
    let d = tempfile::tempdir().unwrap();
    let s = svc(kind, d.path(), false);
    let a = s.add("p1", "Prefers short answers.", &["decisions".into()], Some("2026-01-02"), "test").unwrap();
    let b = s.add("p1", "Joined in January.\nSecond line kept.", &["history".into()], Some("2026-01-01"), "test").unwrap();
    s.add("p2", "Likes tea", &[], None, "test").unwrap();
    // validation
    assert!(s.add("p1", "x", &["nope".into()], None, "t").is_err(), "tag allow-list");
    assert!(s.add("p1", &"y".repeat(201), &[], None, "t").is_err(), "max chars");
    assert!(s.add("p1", "a <!-- seogo {} --> b", &[], None, "t").is_err(), "metadata comment");
    assert!(s.add("../evil", "x", &[], None, "t").is_err(), "owner outside the store");
    // list order: by date
    let l = s.list(Some("p1"), &ListFilter::default()).unwrap();
    assert_eq!(l.iter().map(|m| m.id.clone()).collect::<Vec<_>>(), vec![b.id.clone(), a.id.clone()]);
    assert_eq!(l[0].text, "Joined in January.\nSecond line kept.");
    // update (append mode): old archived with a pointer, new active
    let (new, old) = s.update(&a.id, "Prefers very short answers.").unwrap();
    let old = old.unwrap();
    assert_eq!(old.status, "archived");
    assert!(old.reason.contains(&new.id));
    assert_eq!(new.source, format!("update-of:{}", a.id));
    assert!(s.update(&a.id, "again").is_err(), "archived entries cannot be updated");
    // forget = archive with a reason
    let f = s.forget(&b.id, "duplicate").unwrap();
    assert_eq!(f.status, "archived");
    assert_eq!(s.list(Some("p1"), &ListFilter::default()).unwrap().len(), 1);
    assert_eq!(s.list(Some("p1"), &ListFilter { status: Some("all".into()), ..Default::default() }).unwrap().len(), 3);
    // search
    assert_eq!(s.search("short answers", None, false).unwrap().len(), 1);
    assert_eq!(s.search("short answers", None, true).unwrap().len(), 2);
    assert_eq!(s.search("tea", Some("p2"), false).unwrap().len(), 1);
    // nothing holds the words as written: similar entries, with the same filters
    let similar = |q: &str, owner, all| {
        let (v, similar) = s.search_or_similar(q, owner, all).unwrap();
        (v.into_iter().map(|m| m.text).collect::<Vec<_>>(), similar)
    };
    let (now, before) = ("Prefers very short answers.".to_string(), "Prefers short answers.".to_string());
    assert_eq!(similar("short answers", None, true), (vec![before.clone(), now.clone()], false));
    assert_eq!(similar("long answers", None, false), (vec![], false), "one word of two is not enough");
    assert_eq!(similar("shortanswers", None, false), (vec![now.clone()], true), "an archived entry stays out");
    assert_eq!(similar("shortanswers", None, true), (vec![before, now], true));
    assert_eq!(similar("shortanswers", Some("p2"), true), (vec![], false), "another owner");
    assert_eq!(similar("Likes, tea!", None, false), (vec!["Likes tea".into()], true));
    assert_eq!(similar("likes \u{6771}\u{4eac}", None, false), (vec![], false), "a word of another script counts");
    assert_eq!(similar("?!", None, false), (vec![], false));
    assert_eq!(similar(&"tea? ".repeat(51), None, false), (vec![], false), "a pasted text is no question");
    assert!(s.search("shortanswers", None, false).unwrap().is_empty(), "the exact search stays exact");
    assert!(s.search_or_similar(" ", None, false).is_err());
    // conflict: an entry that is not the one that was read is refused
    let cur = s.backend.get(&new.id).unwrap().unwrap();
    let mut x = cur.clone();
    x.text = "changed elsewhere".into();
    let e =
        s.backend.apply("p1", &[Change::Replace { item: x, old: Box::new(MemoryItem { updated: "1999-01-01T00:00:00Z".into(), ..cur.clone() }) }]).unwrap_err();
    assert!(e.is(Kind::Conflict) && e.text == format!("conflict: memory {} was changed concurrently", cur.id), "{e}");
    let e = s.backend.apply("p1", &[Change::Insert(cur.clone())]).unwrap_err();
    assert!(e.is(Kind::Exists) && e.text == format!("memory {} already exists", cur.id), "{e}");
    assert_eq!(s.backend.get(&new.id).unwrap().unwrap(), cur);
    // read-only service refuses writes
    let ro = svc(kind, d.path(), true);
    assert!(ro.add("p1", "x", &[], None, "t").unwrap_err().contains("read-only"));
    assert_eq!(ro.list(None, &ListFilter::default()).unwrap().len(), 2);
}

#[test]
fn markdown_backend() {
    suite("markdown");
}

#[test]
fn sqlite_backend() {
    suite("sqlite");
}

#[test]
fn markdown_format_is_one_file_per_entry() {
    let d = tempfile::tempdir().unwrap();
    let s = svc("markdown", d.path(), false);
    let a = s.add("p1", "First fact.\nWith a second line.", &["history".into()], Some("2026-01-01"), "t").unwrap();
    let b = s.add("p1", "Second fact.", &[], Some("2026-01-02"), "t").unwrap();
    s.forget(&a.id, "outdated").unwrap();
    assert!(seogo::util::is_ulid(&a.id), "{}", a.id);
    let text = std::fs::read_to_string(d.path().join(format!("m/p1/{}.md", a.id))).unwrap();
    assert!(text.starts_with("---\nformat: seogo-memory/1\nid: "), "{text}");
    assert!(text.contains("\nstatus: archived\n") && text.contains("\nreason: \"outdated\"\n"), "{text}");
    assert!(text.ends_with("---\nFirst fact.\nWith a second line.\n"), "{text}");
    // a parsed entry renders back byte for byte
    let m = memory::markdown::parse_item(&text).unwrap();
    assert_eq!(memory::markdown::render_item(&m, None), text);
    assert!(d.path().join(format!("m/p1/{}.md", b.id)).exists());
}

#[test]
fn markdown_detects_concurrent_file_edit() {
    let d = tempfile::tempdir().unwrap();
    let s = svc("markdown", d.path(), false);
    let a = s.add("p1", "Fact.", &[], Some("2026-01-01"), "t").unwrap();
    // someone edits the file by hand while an update is in flight
    let path = d.path().join(format!("m/p1/{}.md", a.id));
    let store = memory::markdown::MarkdownStore::open(&d.path().join("m"), "Active", "Archived").unwrap();
    let p2 = path.clone();
    *store.before_commit.lock().unwrap() = Some(Box::new(move |_: &Path| {
        let t = std::fs::read_to_string(&p2).unwrap();
        std::fs::write(&p2, t.replace("Fact.", "Fact, edited by hand.")).unwrap();
    }));
    let mut x = a.clone();
    x.text = "Fact v2.".into();
    let e = memory::Backend::apply(&store, "p1", &[Change::Replace { item: x, old: Box::new(a.clone()) }]).unwrap_err();
    assert!(e.is(Kind::Conflict) && e.text.starts_with("conflict: "), "{e}");
    assert!(std::fs::read_to_string(&path).unwrap().contains("edited by hand"));
}

/// Somebody edits an entry by hand, and leaves its `updated` alone, after seogo
/// read it and before it is changed.
#[test]
fn an_edit_by_hand_without_a_new_time_is_a_conflict() {
    let d = tempfile::tempdir().unwrap();
    let s = svc("markdown", d.path(), false);
    let a = s.add("p1", "Fact.", &[], Some("2026-01-01"), "t").unwrap();
    let path = d.path().join(format!("m/p1/{}.md", a.id));
    let by_hand = std::fs::read_to_string(&path).unwrap().replace("Fact.", "Fact, edited by hand.");
    std::fs::write(&path, &by_hand).unwrap();
    let item = MemoryItem { status: "archived".into(), ..a.clone() };
    let e = s.backend.apply("p1", &[Change::Replace { item, old: Box::new(a.clone()) }]).unwrap_err().text;
    assert!(e.contains("conflict"), "{e}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), by_hand);
    // other line ends are no change
    std::fs::write(&path, by_hand.replace("Fact, edited by hand.", "Fact.").replace('\n', "\r\n")).unwrap();
    s.update(&a.id, "Fact v2.").unwrap();
}

/// The same while an owner's old file is converted to one file per entry.
#[test]
fn an_edit_while_an_old_file_is_converted_stays() {
    let d = tempfile::tempdir().unwrap();
    let dir = d.path().join("m");
    let store = memory::markdown::MarkdownStore::open(&dir, "Active", "Archived").unwrap();
    let a = svc("markdown", d.path(), false).add("p1", "Fact.", &[], Some("2026-01-01"), "t").unwrap();
    let entry = dir.join(format!("p1/{}.md", a.id));
    std::fs::remove_file(&entry).unwrap();
    let old = dir.join("p1.md");
    let by_hand = store.render("p1", std::slice::from_ref(&a)).replace("Fact.", "Fact, edited by hand.");
    std::fs::write(&old, store.render("p1", &[a])).unwrap();
    let (path, text) = (old.clone(), by_hand.clone());
    seogo::txn::fault::on("memory_upgrade", move || std::fs::write(path, text).unwrap());
    let e = store.upgrade(false).unwrap_err();
    assert!(e.contains("conflict") || e.contains("changed"), "{e}");
    assert_eq!(std::fs::read_to_string(&old).unwrap(), by_hand);
    assert!(!entry.exists());
    store.upgrade(false).unwrap();
    assert!(std::fs::read_to_string(&entry).unwrap().contains("edited by hand") && !old.exists());
}

/// small format differences are accepted; a broken file is reported and
/// skipped while every other entry still loads.
#[test]
fn markdown_tolerates_small_differences_and_isolates_broken_files() {
    let d = tempfile::tempdir().unwrap();
    let s = svc("markdown", d.path(), false);
    let a = s.add("p1", "Kept.", &["history".into()], Some("2026-01-01"), "t").unwrap();
    let b = s.add("p1", "Also kept.", &[], Some("2026-01-02"), "t").unwrap();
    let pa = d.path().join(format!("m/p1/{}.md", a.id));
    // BOM, CRLF, trailing spaces, a comment and an unknown key
    let t = std::fs::read_to_string(&pa).unwrap();
    let messy = format!("\u{feff}{}", t.replace("status: active\n", "status: active   \n# note by hand\nreviewed_by: someone\n").replace('\n', "\r\n"));
    std::fs::write(&pa, messy).unwrap();
    // a file that cannot be read
    std::fs::write(d.path().join("m/p1/broken.md"), "no frontmatter here\n").unwrap();
    let store = memory::markdown::MarkdownStore::open(&d.path().join("m"), "Active", "Archived").unwrap();
    let (items, problems) = store.scan();
    let mut ids: Vec<&str> = items.iter().map(|m| m.id.as_str()).collect();
    ids.sort();
    let mut want = vec![a.id.as_str(), b.id.as_str()];
    want.sort();
    assert_eq!(ids, want);
    assert_eq!(items.iter().find(|m| m.id == a.id).unwrap().text, "Kept.");
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("broken.md"), "{problems:?}");
    // the service keeps working
    assert_eq!(s.list(Some("p1"), &ListFilter::default()).unwrap().len(), 2);
    s.forget(&a.id, "done").unwrap();
    // a newer format is refused for that file only
    std::fs::write(d.path().join("m/p1/future.md"), "---\nformat: seogo-memory/9\nid: future\nowner: p1\n---\nx\n").unwrap();
    let (_, problems) = store.scan();
    assert!(problems.iter().any(|p| p.contains("future.md") && p.contains("upgrade seogo")), "{problems:?}");
}

/// The earlier one-file-per-owner layout is still read and written, and
/// `upgrade` converts it without changing any entry.
#[test]
fn legacy_owner_files_are_read_and_upgraded() {
    let d = tempfile::tempdir().unwrap();
    let dir = d.path().join("m");
    std::fs::create_dir_all(&dir).unwrap();
    let store = memory::markdown::MarkdownStore::open(&dir, "Active", "Archived").unwrap();
    let old = |id: &str, text: &str, date: &str| memory::MemoryItem {
        id: id.into(),
        owner: "p1".into(),
        text: text.into(),
        tags: vec!["history".into()],
        date: date.into(),
        created: "2026-01-01T00:00:00.000Z".into(),
        updated: "2026-01-01T00:00:00.000Z".into(),
        status: "active".into(),
        source: "import".into(),
        reason: String::new(),
        expires: String::new(),
    };
    let items = vec![old("m20260101-0000000a", "Old one.", "2026-01-01"), old("m20260102-0000000b", "Old two.", "2026-01-02")];
    std::fs::write(dir.join("p1.md"), store.render("p1", &items)).unwrap();
    let s = MemoryService::new(memory::open("markdown", &dir).unwrap(), &cfg(false), 0, false).unwrap();
    assert_eq!(s.list(Some("p1"), &ListFilter::default()).unwrap().len(), 2);
    // old ids still work for writes; new entries use the new layout
    s.forget("m20260101-0000000a", "outdated").unwrap();
    let n = s.add("p1", "New one.", &[], Some("2026-01-03"), "t").unwrap();
    assert!(dir.join(format!("p1/{}.md", n.id)).exists());
    assert!(std::fs::read_to_string(dir.join("p1.md")).unwrap().contains("## Archived\n\n- 2026-01-01 Old one."));
    let before: Vec<String> = {
        let mut v: Vec<String> =
            s.list(Some("p1"), &ListFilter { status: Some("all".into()), ..Default::default() }).unwrap().iter().map(|m| m.digest()).collect();
        v.sort();
        v
    };
    let dry = store.upgrade(true).unwrap();
    assert_eq!(dry["entries"], 2);
    assert!(dir.join("p1.md").exists(), "dry run writes nothing");
    store.upgrade(false).unwrap();
    assert!(!dir.join("p1.md").exists());
    assert!(dir.join("p1/m20260101-0000000a.md").exists());
    let after: Vec<String> = {
        let mut v: Vec<String> =
            s.list(Some("p1"), &ListFilter { status: Some("all".into()), ..Default::default() }).unwrap().iter().map(|m| m.digest()).collect();
        v.sort();
        v
    };
    assert_eq!(before, after, "no entry changed");
}

fn fill(kind: &str, dir: &Path) {
    let s = svc(kind, dir, false);
    let a = s.add("p1", "One.", &["history".into()], Some("2026-01-01"), "t").unwrap();
    s.add("p1", "Two\nlines.", &[], Some("2026-01-02"), "t").unwrap();
    s.add("p2", "Three.", &["decisions".into()], None, "t").unwrap();
    s.forget(&a.id, "old").unwrap();
}

#[test]
fn migrate_round_trip_both_directions() {
    for (from, to) in [("markdown", "sqlite"), ("sqlite", "markdown")] {
        let d1 = tempfile::tempdir().unwrap();
        let d2 = tempfile::tempdir().unwrap();
        fill(from, d1.path());
        let r = migrate::migrate(&spec(from, d1.path()), &spec(to, d2.path()), false, false, false, &[]).unwrap();
        assert_eq!(r["verified"], true, "{r}");
        let a = memory::open(from, &memory::parse_spec(&spec(from, d1.path())).unwrap().1).unwrap().all().unwrap();
        let b = memory::open(to, &memory::parse_spec(&spec(to, d2.path())).unwrap().1).unwrap().all().unwrap();
        let mut a: Vec<String> = a.iter().map(|m| m.digest()).collect();
        let mut b: Vec<String> = b.iter().map(|m| m.digest()).collect();
        a.sort();
        b.sort();
        assert_eq!(a, b);
        assert_eq!(a.len(), 3);
        // source untouched
        assert_eq!(memory::open(from, &memory::parse_spec(&spec(from, d1.path())).unwrap().1).unwrap().all().unwrap().len(), 3);
        // and back again into a fresh store: identical
        let d3 = tempfile::tempdir().unwrap();
        migrate::migrate(&spec(to, d2.path()), &spec(from, d3.path()), false, false, false, &[]).unwrap();
        let mut c: Vec<String> =
            memory::open(from, &memory::parse_spec(&spec(from, d3.path())).unwrap().1).unwrap().all().unwrap().iter().map(|m| m.digest()).collect();
        c.sort();
        assert_eq!(a, c);
    }
}

/// With the workspace's owner type, markdown -> sqlite -> markdown gives the
/// same files byte for byte (the owner stays `person:<id>`).
#[test]
fn migrate_round_trip_keeps_typed_owners_byte_for_byte() {
    let d1 = tempfile::tempdir().unwrap();
    let m1 = memory::markdown::MarkdownStore::open_typed(&d1.path().join("m"), "Active", "Archived", Some("person".into())).unwrap();
    let s = MemoryService::new(Box::new(m1), &cfg(false), 0, false).unwrap();
    s.add("p1", "  padded  ", &[], Some("2026-01-01"), "t").unwrap();
    s.add("p1", "tab\there\n---\ncafé ü 🙂", &["history".into()], Some("2026-01-02"), "t").unwrap();
    let files = |d: &Path| {
        let mut v: Vec<(String, Vec<u8>)> = Vec::new();
        for e in std::fs::read_dir(d.join("m/p1")).unwrap().flatten() {
            v.push((e.file_name().to_string_lossy().to_string(), std::fs::read(e.path()).unwrap()));
        }
        v.sort();
        v
    };
    let before = files(d1.path());
    assert!(String::from_utf8_lossy(&before[0].1).contains("owner: person:p1"));
    let d2 = tempfile::tempdir().unwrap();
    let d3 = tempfile::tempdir().unwrap();
    let r = migrate::migrate_typed(&spec("markdown", d1.path()), &spec("sqlite", d2.path()), false, false, false, &[], Some("person")).unwrap();
    assert_eq!(r["verified"], true, "{r}");
    migrate::migrate_typed(&spec("sqlite", d2.path()), &spec("markdown", d3.path()), false, false, false, &[], Some("person")).unwrap();
    assert_eq!(files(d3.path()), before);
}

#[test]
fn migrate_refuses_non_empty_target_and_dry_run_writes_nothing() {
    let d1 = tempfile::tempdir().unwrap();
    let d2 = tempfile::tempdir().unwrap();
    fill("markdown", d1.path());
    svc("sqlite", d2.path(), false).add("p9", "Existing.", &[], None, "t").unwrap();
    let r = migrate::migrate(&spec("markdown", d1.path()), &spec("sqlite", d2.path()), false, false, false, &[]).unwrap();
    assert_eq!(r["ok"], false);
    let r = migrate::migrate(&spec("markdown", d1.path()), &spec("sqlite", d2.path()), true, false, true, &[]).unwrap();
    assert_eq!(r["dry_run"], true);
    assert_eq!(r["target_entries_after"], 4);
    assert_eq!(svc("sqlite", d2.path(), true).list(None, &ListFilter { status: Some("all".into()), ..Default::default() }).unwrap().len(), 1);
    let r = migrate::migrate(&spec("markdown", d1.path()), &spec("sqlite", d2.path()), false, true, false, &[]).unwrap();
    assert_eq!(r["target_entries_after"], 3, "--force replaces");
    assert!(migrate::migrate(&spec("markdown", d1.path()), &spec("sqlite", d2.path()), true, true, false, &[]).is_err());
}

#[test]
fn migrate_merge_reports_conflicts_newer_wins() {
    let d1 = tempfile::tempdir().unwrap();
    let d2 = tempfile::tempdir().unwrap();
    fill("markdown", d1.path());
    migrate::migrate(&spec("markdown", d1.path()), &spec("sqlite", d2.path()), false, false, false, &[]).unwrap();
    // change one entry in the source (newer) and add one in the target
    let src = svc("markdown", d1.path(), false);
    let e = src.list(Some("p2"), &ListFilter::default()).unwrap().remove(0);
    std::thread::sleep(std::time::Duration::from_millis(1100));
    src.forget(&e.id, "merged later").unwrap();
    svc("sqlite", d2.path(), false).add("p3", "Only in target.", &[], None, "t").unwrap();
    let r = migrate::migrate(&spec("markdown", d1.path()), &spec("sqlite", d2.path()), true, false, false, &[]).unwrap();
    assert_eq!(r["conflicts"].as_array().unwrap().len(), 1, "{r}");
    assert_eq!(r["conflicts"][0]["kept"], "source");
    assert_eq!(r["target_entries_after"], 4);
    let t = svc("sqlite", d2.path(), true);
    assert_eq!(t.backend.get(&e.id).unwrap().unwrap().status, "archived");
}

#[test]
fn migrate_refuses_while_a_server_holds_the_store() {
    let d1 = tempfile::tempdir().unwrap();
    let d2 = tempfile::tempdir().unwrap();
    fill("markdown", d1.path());
    let _held = memory::hold_presence("markdown", &d1.path().join("m")).unwrap();
    let e = migrate::migrate(&spec("markdown", d1.path()), &spec("sqlite", d2.path()), false, false, false, &[]).unwrap_err();
    assert!(e.contains("in use"), "{e}");
}

#[test]
fn store_inside_protected_path_is_refused() {
    let d = tempfile::tempdir().unwrap();
    let protected = vec![".tool/state".to_string()];
    assert!(memory::guard_location(&d.path().join(".tool/state/x"), &protected).is_err());
    assert!(memory::guard_location(&d.path().join(".tool/statement"), &protected).is_ok());
    let d2 = tempfile::tempdir().unwrap();
    let to = format!("markdown:{}", d.path().join(".tool/state/m").display());
    fill("markdown", d2.path());
    assert!(migrate::migrate(&spec("markdown", d2.path()), &to, false, false, false, &protected).unwrap_err().contains("protected"));
}

#[test]
fn import_is_lossless_and_idempotent() {
    let fx = common::fixture();
    let r = migrate::import(&fx.ws, None, None, true).unwrap();
    assert_eq!(r["new"], 4);
    assert_eq!(r["placeholders_skipped"], 2);
    assert_eq!(r["failed_lines"][0]["source"], "people/0002-bora/MEMORY.md:5");
    assert!(!fx.root().join("memories").exists(), "dry run leaves no trace");
    migrate::import(&fx.ws, None, None, false).unwrap();
    let items = fx.ws.memory().unwrap().unwrap().list(Some("0001"), &ListFilter::default()).unwrap();
    let texts: Vec<(&str, &str, &str)> = items.iter().map(|m| (m.date.as_str(), m.text.as_str(), m.source.as_str())).collect();
    assert!(
        texts.contains(&("2026-01-05", "Chose plain files over a database.\nThe second line of the same entry.", "people/0001-ada/MEMORY.md:10")),
        "{texts:?}"
    );
    assert!(texts.contains(&("", "Undated note about the analytical engine.", "people/0001-ada/MEMORY.md:7")), "{texts:?}");
    assert!(items.iter().any(|m| m.tags == vec!["decisions".to_string()]));
    let again = migrate::import(&fx.ws, None, None, false).unwrap();
    assert_eq!(again["new"], 0);
    assert_eq!(again["already_imported"], 4);
    // legacy files are untouched
    assert!(fx.read("people/0001-ada/MEMORY.md").contains("Chose plain files"));
    // memories appear in bundles of their owner
    let b = seogo::tools::bundle(&fx.ws, "room", "Dev", &[], &[]).unwrap();
    assert!(b.contains("## memories") && b.contains("Chose plain files"), "{b}");
}

#[test]
fn review_lists_recent_changes() {
    let fx = common::fixture();
    seogo::tools::memory_add(&fx.ws, seogo::tools::NewMemory { owner: "Cy Young", text: "Runs the on-call rota.", source: "t", ..Default::default() }).unwrap();
    let dup =
        seogo::tools::memory_add(&fx.ws, seogo::tools::NewMemory { owner: "Cy Young", text: "Runs  the on-call rota.", source: "t", ..Default::default() })
            .unwrap();
    assert_eq!(dup["duplicate"], true);
    assert!(
        seogo::tools::memory_add(&fx.ws, seogo::tools::NewMemory { owner: "Cy Young", text: "password: hunter2", source: "t", ..Default::default() }).is_err()
    );
    assert!(
        seogo::tools::memory_add(&fx.ws, seogo::tools::NewMemory { owner: "Cy Young", text: "passcode = 1234", source: "t", ..Default::default() }).is_err(),
        "configured pattern"
    );
    let r = migrate::review(&fx.ws, None, 7).unwrap();
    assert_eq!(r["owners"]["0003"]["added"].as_array().unwrap().len(), 1, "{r}");
}

/// A workspace without a [write] table (e.g. `seogo init` with memory-only
/// access) still audits memory writes, so `seogo commit` commits them.
#[test]
fn memory_writes_are_committed_without_a_write_table() {
    let fx = common::fixture();
    let cfg = fx.read("seogo.toml");
    let (head, rest) = cfg.split_once("[write]\n").unwrap();
    let tail = &rest[rest.find("[resources]").unwrap()..];
    fx.write("seogo.toml", &format!("{head}{tail}"));
    fx.ws.invalidate();
    let root = fx.root();
    let git = |args: &[&str]| {
        let o = std::process::Command::new("git").args(args).current_dir(root).output().unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.name", "Test"]);
    git(&["config", "user.email", "test@example.com"]);
    git(&["config", "core.autocrlf", "false"]);
    std::fs::write(root.join(".gitignore"), "/.seogo/local/\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "init"]);
    let v = seogo::tools::memory_add(&fx.ws, seogo::tools::NewMemory { owner: "0001", text: "Committed fact.", source: "t", ..Default::default() }).unwrap();
    seogo::tools::audit_memory(&fx.ws, &common::hr(), "memory_add", "0001", &[v["item"]["id"].as_str().unwrap()], &Default::default()).unwrap();
    assert!(root.join(".seogo/local/audit.jsonl").is_file());
    let c = seogo::write::commit(&fx.ws, false).unwrap();
    assert_eq!(c["files"].as_array().unwrap().len(), 1, "{c}");
}

/// `seogo memory add` can send a room token (--room-token or
/// SEOGO_ROOM_TOKEN) for a room that needs one.
#[test]
fn cli_memory_add_sends_the_room_token() {
    let fx = common::fixture();
    let cfg = fx.ws.config().unwrap();
    let token = seogo::perms::issue_room_token(&cfg, "HR").unwrap();
    let run = |extra: &[&str], env: Option<&str>| {
        let mut args = vec!["--workspace", fx.root().to_str().unwrap(), "memory", "add", "--owner", "0001", "--text"];
        args.extend_from_slice(extra);
        let mut cmd = common::seogo();
        cmd.args(&args).env_remove("SEOGO_ROOM_TOKEN").env("SEOGO_STATE_DIR", fx.dir.path().join("state"));
        if let Some(t) = env {
            cmd.env("SEOGO_ROOM_TOKEN", t);
        }
        let o = cmd.output().unwrap();
        (o.status.success(), String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr))
    };
    let (ok, out) = run(&["No token.", "--room", "HR", "--actor", "t"], None);
    assert!(!ok && out.contains("room_token"), "{out}");
    let (ok, out) = run(&["With a token.", "--room", "HR", "--actor", "t", "--room-token", &token], None);
    assert!(ok, "{out}");
    let (ok, out) = run(&["Token from the environment.", "--room", "HR", "--actor", "t"], Some(&token));
    assert!(ok, "{out}");
    let (ok, out) = run(&["Wrong token.", "--room", "HR", "--actor", "t", "--room-token", "nope"], None);
    assert!(!ok && out.contains("does not match"), "{out}");
}

/// An update in append mode changes two files (the old entry is archived,
/// the new one added). If the second cannot be written, the first gets its
/// old content back: no entry is left "superseded by" one that does not
/// exist.
#[test]
fn markdown_multi_file_writes_are_all_or_nothing() {
    let d = tempfile::tempdir().unwrap();
    let s = svc("markdown", d.path(), false);
    let a = s.add("p1", "Fact.", &[], Some("2026-01-01"), "t").unwrap();
    let path = d.path().join(format!("m/p1/{}.md", a.id));
    let before = std::fs::read_to_string(&path).unwrap();
    let store = memory::markdown::MarkdownStore::open(&d.path().join("m"), "Active", "Archived").unwrap();
    // the new entry's file cannot be created (a folder is in the way)
    *store.before_commit.lock().unwrap() = Some(Box::new(move |p: &Path| {
        if !p.exists() {
            std::fs::create_dir_all(p).unwrap();
        }
    }));
    let mut archived = a.clone();
    archived.status = "archived".into();
    archived.reason = "superseded by NEW".into();
    let mut new = a.clone();
    new.id = "01NEWENTRY0000000000000000".into();
    new.text = "Fact v2.".into();
    let e = memory::Backend::apply(&store, "p1", &[Change::Replace { item: archived, old: Box::new(a.clone()) }, Change::Insert(new)]).unwrap_err().text;
    assert!(e.contains("restored"), "{e}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), before, "the first file has its old content");
    let left: Vec<String> = std::fs::read_dir(d.path().join("m/p1"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.contains(".tmp"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

/// Entries are read only from regular files: a symlinked entry is skipped,
/// and a legacy file that is not UTF-8 is an error, not a lossy guess.
#[cfg(unix)]
#[test]
fn markdown_skips_symlinked_entries() {
    let d = tempfile::tempdir().unwrap();
    let s = svc("markdown", d.path(), false);
    let a = s.add("p1", "Real.", &[], Some("2026-01-01"), "t").unwrap();
    let outside = d.path().join("outside.md");
    std::fs::copy(d.path().join(format!("m/p1/{}.md", a.id)), &outside).unwrap();
    std::os::unix::fs::symlink(&outside, d.path().join("m/p1/01LINKED00000000000000000.md")).unwrap();
    let store = memory::markdown::MarkdownStore::open(&d.path().join("m"), "Active", "Archived").unwrap();
    let (items, _) = store.scan();
    assert_eq!(items.len(), 1);
}

#[test]
fn markdown_legacy_files_must_be_utf8() {
    let d = tempfile::tempdir().unwrap();
    let m = d.path().join("m");
    std::fs::create_dir_all(&m).unwrap();
    let store = memory::markdown::MarkdownStore::open(&m, "Active", "Archived").unwrap();
    let mut text = b"# p1\n\n## Active\n\n- 2026-01-01 caf".to_vec();
    text.push(0xe9); // Latin-1, not UTF-8
    text.extend_from_slice(b"\n  <!-- seogo {\"id\":\"m1\",\"tags\":[],\"date\":\"2026-01-01\",\"created\":\"x\",\"updated\":\"x\",\"source\":\"\",\"reason\":\"\"} -->\n\n## Archived\n\n");
    std::fs::write(m.join("p1.md"), &text).unwrap();
    let (items, problems) = store.scan();
    assert!(items.is_empty() && problems.iter().any(|p| p.contains("UTF-8")), "{problems:?}");
}

/// the cached memory service follows every memory setting, not only
/// the backend and path.
#[test]
fn memory_service_follows_changed_settings() {
    let fx = common::fixture();
    let m = fx.ws.memory().unwrap().unwrap();
    assert!(m.plan_add("0001", "x", &["episodes".into()], None, None, "t").is_err());
    let toml = fx.read("seogo.toml").replace("allowed_tags = [\"history\", \"decisions\"]", "allowed_tags = [\"history\", \"decisions\", \"episodes\"]");
    std::thread::sleep(std::time::Duration::from_millis(20));
    fx.write("seogo.toml", &toml);
    let m = fx.ws.memory().unwrap().unwrap();
    assert!(m.plan_add("0001", "x", &["episodes".into()], None, None, "t").is_ok());
}

/// H3: an entry the source cannot read is not "verified" away, and the
/// target keeps what it had; a missing source is not an empty store.
#[test]
fn migrate_refuses_unreadable_or_missing_sources_and_keeps_the_target() {
    let good = tempfile::tempdir().unwrap();
    svc("sqlite", good.path(), false).add("alice", "Kept.", &[], None, "t").unwrap();
    let count = |d: &Path| svc("sqlite", d, true).list(None, &ListFilter { status: Some("all".into()), ..Default::default() }).unwrap().len();
    assert_eq!(count(good.path()), 1);
    // a source entry in a newer format
    let bad = tempfile::tempdir().unwrap();
    let f = bad.path().join("m/alice");
    std::fs::create_dir_all(&f).unwrap();
    std::fs::write(f.join("one.md"), "---\nformat: seogo-memory/2\nid: one\nowner: alice\n---\nnew format\n").unwrap();
    for dry in [true, false] {
        let e = migrate::migrate(&spec("markdown", bad.path()), &spec("sqlite", good.path()), false, true, dry, &[]).unwrap_err();
        assert!(e.contains("could not be read") && e.contains("nothing changed"), "{e}");
    }
    assert_eq!(count(good.path()), 1, "target untouched");
    // a source that does not exist
    let none = tempfile::tempdir().unwrap();
    let e = migrate::migrate(&spec("markdown", none.path()), &spec("sqlite", good.path()), false, true, false, &[]).unwrap_err();
    assert!(e.contains("does not exist"), "{e}");
    let e = migrate::migrate(&spec("sqlite", none.path()), &spec("markdown", good.path()), false, false, false, &[]).unwrap_err();
    assert!(e.contains("does not exist"), "{e}");
    assert!(!none.path().join("m.db").exists(), "a missing SQLite source is not created");
    assert_eq!(count(good.path()), 1);
    // an unreadable target entry is not deleted by --force
    let src = tempfile::tempdir().unwrap();
    svc("markdown", src.path(), false).add("bob", "New.", &[], None, "t").unwrap();
    let tgt = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tgt.path().join("m/alice")).unwrap();
    std::fs::write(tgt.path().join("m/alice/one.md"), "---\nformat: seogo-memory/2\nid: one\nowner: alice\n---\nx\n").unwrap();
    let e = migrate::migrate(&spec("markdown", src.path()), &spec("markdown", tgt.path()), false, true, false, &[]).unwrap_err();
    assert!(e.contains("target") && e.contains("could not be read"), "{e}");
    assert!(tgt.path().join("m/alice/one.md").exists());
}

/// Re-review E: the files read and the listing errors come from one walk.
/// When only the first listing of an owner folder fails, that failure is
/// reported with the entries it hid, and a forced migration stops instead
/// of copying an incomplete store.
#[test]
fn a_listing_error_in_the_only_walk_is_reported() {
    let d1 = tempfile::tempdir().unwrap();
    fill("markdown", d1.path());
    let b = memory::open("markdown", &memory::parse_spec(&spec("markdown", d1.path())).unwrap().1).unwrap();
    let total = b.all().unwrap().len();
    seogo::txn::fault::set("memory_list_owner");
    let (items, problems) = b.all_checked().unwrap();
    assert!(items.len() < total, "the failed folder's entries are missing");
    assert!(problems.iter().any(|p| p.contains("injected failure")), "{problems:?}");
    // the same through a forced migration: nothing is written
    let d2 = tempfile::tempdir().unwrap();
    seogo::txn::fault::set("memory_list_owner");
    let e = migrate::migrate(&spec("markdown", d1.path()), &spec("sqlite", d2.path()), false, true, false, &[]).unwrap_err();
    assert!(e.contains("could not be read"), "{e}");
    let dst = memory::open("sqlite", &memory::parse_spec(&spec("sqlite", d2.path())).unwrap().1).unwrap();
    assert!(dst.all().unwrap().is_empty());
}

/// The audit log says of a new entry that nothing was there before, and of a corrected one what was;
/// a write that comes again is there once.
#[test]
fn what_was_there_before_a_memory_write() {
    let fx = common::fixture();
    let c = common::hr();
    let add = |owner, text| {
        let m = seogo::tools::NewMemory { owner, text, source: "t", caller: Some(&c), ..Default::default() };
        seogo::tools::memory_add(&fx.ws, m).unwrap()
    };
    add("0002", "Has a red boat.");
    let old = add("0001", "Rows on Sundays.")["item"]["id"].as_str().unwrap().to_string();
    let store = fx.ws.memory().unwrap().unwrap();
    let new = add("0001", "Plays the cello.");
    // again: by its text it is the same one
    let again = add("0001", "Plays the cello.");
    assert!(again["duplicate"] == true && again["item"]["id"] == new["item"]["id"], "{again}");
    seogo::tools::memory_update(&fx.ws, &old, "Rows on Mondays.", false, Some(&c)).unwrap();
    let all = store.backend.of_owner("0001").unwrap();
    assert_eq!(all.iter().filter(|m| m.text == "Plays the cello.").count(), 1);
    // new: nothing was there before; corrected: what the file said
    let log = fx.read(".seogo/local/audit.jsonl");
    let log: Vec<serde_json::Value> = log.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let before = |tool: &str, id: &str| {
        let files = log.iter().filter(|l| l["tool"] == tool).flat_map(|l| l["files"].as_array().unwrap());
        files.filter(|f| f["path"].as_str().unwrap().contains(id)).map(|f| f["before"].is_string()).collect::<Vec<_>>()
    };
    assert_eq!(before("memory_add", new["item"]["id"].as_str().unwrap()), [false]);
    assert_eq!(before("memory_update", &old), [true]);
}

/// The entries of one owner are kept between writes, and an outside change to
/// a file is still seen.
#[test]
fn entries_of_an_owner_follow_their_files() {
    let d = tempfile::tempdir().unwrap();
    let svc = MemoryService::new(memory::open("markdown", d.path()).unwrap(), &cfg(false), 0, false).unwrap();
    let texts = || {
        let mut v: Vec<String> = svc.backend.of_owner("0001").unwrap().into_iter().map(|m| m.text).collect();
        v.sort();
        v
    };
    let hour = std::time::Duration::from_secs(3600);
    let age =
        |p: &std::path::Path, n: u32| std::fs::File::options().write(true).open(p).unwrap().set_modified(std::time::SystemTime::now() - hour * n).unwrap();
    let mut files = Vec::new();
    for t in ["one", "two"] {
        let m = svc.add("0001", t, &[], Some("2026-01-05"), "t").unwrap();
        files.push(d.path().join("0001").join(format!("{}.md", m.id)));
        age(&files[files.len() - 1], 3);
    }
    assert_eq!(texts(), ["one", "two"]);
    assert_eq!(texts(), ["one", "two"]);
    let edit = |p: &std::path::Path, a: &str, b: &str| std::fs::write(p, std::fs::read_to_string(p).unwrap().replace(a, b)).unwrap();
    edit(&files[0], "\none\n", "\nsix\n");
    assert_eq!(texts(), ["six", "two"], "a new time");
    edit(&files[0], "\nsix\n", "\nten\n");
    assert_eq!(texts(), ["ten", "two"], "changed again at once");
    edit(&files[1], "\ntwo\n", "\nthree\n");
    age(&files[1], 3);
    assert_eq!(texts(), ["ten", "three"], "a new size with the same time");
    std::fs::remove_file(&files[1]).unwrap();
    assert_eq!(texts(), ["ten"]);
}

/// A load reads every entry; the first write to an owner after it, and the next
/// load, read only what changed since.
#[test]
fn a_load_remembers_the_entries_it_read() {
    let d = tempfile::tempdir().unwrap();
    let store = || memory::open("markdown", d.path()).unwrap();
    let svc = MemoryService::new(store(), &cfg(false), 0, false).unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(7200);
    let files: Vec<_> = ["one", "two"]
        .map(|t| {
            let m = svc.add("0001", t, &[], Some("2026-01-05"), "t").unwrap();
            let p = d.path().join("0001").join(format!("{}.md", m.id));
            std::fs::File::options().write(true).open(&p).unwrap().set_modified(old).unwrap();
            p
        })
        .into();
    let texts = |mut v: Vec<memory::MemoryItem>| {
        v.sort_by(|a, b| a.text.cmp(&b.text));
        v.into_iter().map(|m| m.text).collect::<Vec<_>>()
    };
    let s = store();
    assert_eq!(texts(s.all().unwrap()), ["one", "two"]);
    // the same time and size: nobody can tell, and it is not read
    let swap = |p: &std::path::Path, a: &str, b: &str| std::fs::write(p, std::fs::read_to_string(p).unwrap().replace(a, b)).unwrap();
    swap(&files[0], "\none\n", "\nsix\n");
    std::fs::File::options().write(true).open(&files[0]).unwrap().set_modified(old).unwrap();
    assert_eq!(texts(s.of_owner("0001").unwrap()), ["one", "two"]);
    assert_eq!(texts(s.all().unwrap()), ["one", "two"]);
    swap(&files[1], "\ntwo\n", "\nten\n");
    assert_eq!(texts(s.all().unwrap()), ["one", "ten"]);
    std::fs::remove_file(&files[0]).unwrap();
    assert_eq!(texts(s.all().unwrap()), ["ten"]);
    assert_eq!(texts(store().all().unwrap()), ["ten"]);
}

/// Two changes within the same tick of the clock leave the same time and size:
/// what changed a moment ago is read again, and is not kept.
#[test]
fn a_file_that_has_just_changed_is_read_again() {
    let d = tempfile::tempdir().unwrap();
    let s = svc("markdown", d.path(), false);
    let m = s.add("p1", "first", &[], None, "test").unwrap();
    let path = d.path().join("m/p1").join(format!("{}.md", m.id));
    let texts = |s: &MemoryService| -> Vec<String> {
        let mut t: Vec<String> = s.list(Some("p1"), &ListFilter::default()).unwrap().into_iter().map(|m| m.text).collect();
        t.extend(s.backend.all().unwrap().into_iter().map(|m| m.text));
        t
    };
    let before = std::fs::read_to_string(&path).unwrap();
    let time = std::fs::metadata(&path).unwrap().modified().unwrap();
    assert_eq!(texts(&s), ["first", "first"]);
    // same length, same time
    std::fs::write(&path, before.replace("first", "other")).unwrap();
    std::fs::File::options().write(true).open(&path).unwrap().set_modified(time).unwrap();
    assert_eq!(texts(&s), ["other", "other"]);
}
