//! Files that other programs have open or change while seogo replaces them.
mod common;
use seogo::txn::{self, Context, Leftover, Plan};
use std::path::Path;

const LOG: &str = ".seogo/audit.jsonl";

fn ctx(root: &Path) -> Context<'_> {
    Context { root, audit_log: LOG, actor: "t", room: "r", tool: "test", targets: vec![], protected: &[] }
}

/// Write these files (None: delete) in one transaction.
fn write(root: &Path, files: &[(&str, Option<&str>)]) -> Result<serde_json::Value, String> {
    let mut p = Plan::default();
    for (rel, text) in files {
        p.put(root, rel, text.map(|t| t.as_bytes().to_vec())).unwrap();
    }
    p.apply(&ctx(root), || Ok(()))
}

fn read(root: &Path, rel: &str) -> String {
    std::fs::read_to_string(root.join(rel)).unwrap_or_else(|_| "(none)".into())
}

/// Folder with a.md, b.md and c.md, each "old".
fn folder() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    for f in ["a.md", "b.md", "c.md"] {
        std::fs::write(d.path().join(f), "old\n").unwrap();
    }
    d
}

/// Nothing of a transaction is left: no journal and no staged file.
fn clean(root: &Path) {
    assert_eq!(txn::leftovers(root), Vec::<String>::new());
    let stray: Vec<_> = std::fs::read_dir(root).unwrap().flatten().map(|e| e.file_name()).filter(|n| n.to_string_lossy().contains("seogo-tmp")).collect();
    assert!(stray.is_empty(), "{stray:?}");
}

/// Do `f` right before the file number `n` (from 0) of the next write is replaced.
fn before_file(n: usize, f: impl FnOnce() + 'static) {
    fn boxed(n: usize, f: Box<dyn FnOnce()>) {
        txn::fault::on("txn_replace", move || if n == 0 { f() } else { boxed(n - 1, f) });
    }
    boxed(n, Box::new(f));
}

/// Somebody saves a file after the last comparison of all files and before this
/// one is replaced: their text stays, everything else is taken back, and the
/// caller gets the error of the comparison before.
#[test]
fn an_edit_right_before_the_rename_is_a_conflict() {
    for (change, theirs) in [(Some("seogo\n"), "by hand\n"), (None, "by hand\n"), (Some("seogo\n"), "(none)")] {
        let d = folder();
        let root = d.path();
        let b = root.join("b.md");
        before_file(1, move || if theirs == "(none)" { std::fs::remove_file(&b).unwrap() } else { std::fs::write(&b, theirs).unwrap() });
        let e = write(root, &[("a.md", Some("seogo\n")), ("b.md", change), ("c.md", Some("seogo\n"))]).unwrap_err();
        assert_eq!(e, "conflict: b.md changed since it was read; nothing written");
        assert_eq!([read(root, "a.md"), read(root, "b.md"), read(root, "c.md")], ["old\n", theirs, "old\n"]);
        clean(root);
        write(root, &[("a.md", Some("next\n"))]).unwrap();
    }
    // a file that seogo wants to create
    let d = folder();
    let (root, new) = (d.path(), d.path().join("new.md"));
    before_file(1, move || std::fs::write(new, "by hand\n").unwrap());
    let e = write(root, &[("a.md", Some("seogo\n")), ("new.md", Some("seogo\n"))]).unwrap_err();
    assert!(e.starts_with("conflict: new.md changed"), "{e}");
    assert_eq!([read(root, "a.md"), read(root, "new.md")], ["old\n", "by hand\n"]);
    clean(root);
}

/// The same while a failed write is taken back.
#[test]
fn an_edit_right_before_a_file_is_put_back_stays() {
    let d = folder();
    let root = d.path();
    let (a, b) = (root.join("a.md"), root.join("b.md"));
    before_file(1, move || std::fs::write(b, "by hand\n").unwrap());
    txn::fault::on("txn_restore", move || std::fs::write(a, "by hand, too\n").unwrap());
    let e = write(root, &[("a.md", Some("seogo\n")), ("b.md", Some("seogo\n"))]).unwrap_err();
    assert!(e.contains("a.md: changed after the transaction"), "{e}");
    assert_eq!([read(root, "a.md"), read(root, "b.md")], ["by hand, too\n", "by hand\n"]);
    assert!(matches!(txn::leftover_status(root, &[])[0].1, Leftover::NeedsPerson(_)));
    std::fs::remove_dir_all(&txn::leftovers(root)[0]).unwrap();
    clean(root);
}

/// The same through a tool: the caller reads again and retries.
#[test]
fn a_tool_answers_conflict_for_an_edit_right_before_the_rename() {
    let fx = common::fixture();
    let page = "wiki/pages/alpha.md";
    let hr = common::hr();
    let o = seogo::wiki::WriteOpts { caller: &hr, dry_run: false, confirm: None };
    let (index, path) = (fx.read("wiki/index.md"), fx.root().join(page));
    before_file(0, move || std::fs::write(path, "# Alpha\n\nby hand\n").unwrap());
    let e = seogo::wiki::page_update(&fx.ws, page, "# Alpha\n\nseogo\n", &o).unwrap_err();
    assert!(seogo::server::error_json(&e).contains("\"code\":\"conflict\""), "{e}");
    // a full disk is no name that was not found
    for full in ["No space left on device (os error 28)", "a.md: There is not enough space on the disk. (os error 112)"] {
        assert!(seogo::server::error_json(full).contains("\"code\":\"unavailable\""), "{full}");
    }
    assert_eq!((fx.read(page).as_str(), fx.read("wiki/index.md")), ("# Alpha\n\nby hand\n", index));
    assert!(txn::leftovers(fx.root()).is_empty());
    seogo::wiki::page_update(&fx.ws, page, "# Alpha\n\nby hand\nseogo\n", &o).unwrap();
    assert_eq!(fx.read(page), "# Alpha\n\nby hand\nseogo\n");
}

/// A process that ends between two renames: a file it had not replaced yet may be
/// anybody's meanwhile.
#[test]
fn recovery_leaves_files_alone_that_were_not_replaced() {
    let d = folder();
    let root = d.path();
    before_file(1, || panic!("power cut"));
    let r = std::panic::catch_unwind(|| write(root, &[("a.md", Some("seogo\n")), ("b.md", Some("seogo\n"))]));
    assert!(r.is_err());
    assert_eq!(read(root, "a.md"), "seogo\n");
    std::fs::write(root.join("b.md"), "by hand\n").unwrap();
    assert_eq!(txn::leftover_status(root, &[])[0].1, Leftover::Recoverable);
    assert!(txn::recover(root, LOG, &[]).unwrap()[0].contains("rolled back"));
    assert_eq!([read(root, "a.md"), read(root, "b.md")], ["old\n", "by hand\n"]);
    clean(root);
}

/// What an earlier version left behind when a file was open in another program:
/// the file still has its old content, so there is nothing to put back.
#[test]
fn a_failed_rollback_of_an_earlier_version_is_finished() {
    let d = folder();
    let root = d.path();
    let dir = root.join(".seogo/local/txn/1-2-3");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("0"), "old\n").unwrap();
    let file = serde_json::json!({"path": "a.md", "tmp": ".seogo-tmp-1-2-3-0", "backup": "0", "after": txn::sha256(b"seogo\n")});
    let j = serde_json::json!({"txn": "1-2-3", "state": "rollback_failed", "files": [file], "new_dirs": []});
    std::fs::write(dir.join("journal.json"), j.to_string()).unwrap();
    assert_eq!(txn::leftover_status(root, &[])[0].1, Leftover::Recoverable);
    write(root, &[("b.md", Some("next\n"))]).unwrap();
    assert_eq!([read(root, "a.md"), read(root, "b.md")], ["old\n", "next\n"]);
    clean(root);
}

/// Only on Windows does an open file stand in the way of a rename.
#[cfg(windows)]
mod open_elsewhere {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::io::BufRead as _;
    use std::os::windows::fs::OpenOptionsExt as _;
    use std::process::{Child, Command, Stdio};
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    /// Open a file as many programs do: others may read and write it, but not
    /// delete or replace it.
    fn open(path: &Path) -> std::io::Result<std::fs::File> {
        std::fs::OpenOptions::new().read(true).share_mode(3).open(path)
    }

    /// Not a test: the other program of the tests below. It opens the file for
    /// so many milliseconds, once or again and again.
    #[test]
    #[ignore]
    fn other_program() {
        let Ok(v) = std::env::var("SEOGO_TEST_HOLD") else { return };
        let mut v = v.splitn(3, '|');
        let (ms, pause, path) = (v.next().unwrap().parse().unwrap(), v.next().unwrap().parse::<u64>().unwrap(), v.next().unwrap());
        let mut f = open(Path::new(path)).ok();
        println!("\nopen");
        loop {
            std::thread::sleep(Duration::from_millis(ms));
            drop(f.take());
            if pause == 0 {
                return;
            }
            std::thread::sleep(Duration::from_millis(pause));
            f = open(Path::new(path)).ok();
        }
    }

    struct Other(Child, #[allow(dead_code)] std::io::Lines<std::io::BufReader<std::process::ChildStdout>>);
    impl Drop for Other {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// Returns when the other process has the file open.
    fn other(path: &Path, ms: u64, pause: u64) -> Other {
        let mut c = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "--nocapture", "open_elsewhere::other_program"])
            .env("SEOGO_TEST_HOLD", format!("{ms}|{pause}|{}", path.display()))
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut out = std::io::BufReader::new(c.stdout.take().unwrap()).lines();
        assert!(out.by_ref().map_while(Result::ok).any(|l| l == "open"));
        Other(c, out)
    }

    #[test]
    fn a_file_open_for_a_moment_is_waited_for() {
        let d = folder();
        let root = d.path();
        let _o = other(&root.join("b.md"), 200, 0);
        write(root, &[("a.md", Some("seogo\n")), ("b.md", Some("seogo\n"))]).unwrap();
        assert_eq!([read(root, "a.md"), read(root, "b.md")], ["seogo\n", "seogo\n"]);
        clean(root);
    }

    /// A PC that stands still during a look: the time to wait is over. The write
    /// is done if the file was closed meanwhile, and refused if it is still open.
    #[test]
    fn a_file_closed_during_the_last_look_is_written() {
        for closed in [true, false] {
            let d = folder();
            let root = d.path();
            let opened = Rc::new(RefCell::new(Some(open(&root.join("a.md")).unwrap())));
            let to_close = opened.clone();
            txn::fault::on("txn_waits", move || {
                // longer than a write waits
                std::thread::sleep(Duration::from_millis(2500));
                if closed {
                    drop(to_close.borrow_mut().take());
                }
            });
            let r = write(root, &[("a.md", Some("seogo\n"))]);
            assert_eq!(opened.borrow().is_none(), closed, "the write did not wait: {r:?}");
            if closed {
                r.unwrap();
            } else {
                let e = r.unwrap_err();
                assert!(e.contains("a.md is open in another program") && e.contains("nothing was written"), "{e}");
            }
            assert_eq!(read(root, "a.md"), if closed { "seogo\n" } else { "old\n" });
            drop(opened);
            clean(root);
        }
    }

    /// Open for 3 seconds, or for good: only the writes to this file fail.
    #[test]
    fn a_file_that_stays_open_stops_only_its_own_writes() {
        for ms in [3000, 600_000] {
            let d = folder();
            let root = d.path();
            let begin = Instant::now();
            let o = other(&root.join("b.md"), ms, 0);
            let e = write(root, &[("a.md", Some("seogo\n")), ("b.md", Some("seogo\n"))]).unwrap_err();
            assert!(e.contains("b.md is open in another program") && e.contains("nothing was written"), "{e}");
            assert!(seogo::server::error_json(&e).contains("\"code\":\"busy\""), "{e}");
            assert_eq!([read(root, "a.md"), read(root, "b.md")], ["old\n", "old\n"]);
            clean(root);
            assert!(!root.join(LOG).exists(), "nothing happened, so nothing is logged");
            write(root, &[("a.md", Some("next\n"))]).unwrap();
            if ms > 3000 {
                drop(o);
            } else {
                std::thread::sleep(Duration::from_millis(3200).saturating_sub(begin.elapsed()));
            }
            write(root, &[("b.md", Some("next\n"))]).unwrap();
            assert_eq!([read(root, "a.md"), read(root, "b.md")], ["next\n", "next\n"]);
            clean(root);
        }
    }

    #[test]
    fn writes_go_on_while_another_program_reads_again_and_again() {
        let d = folder();
        let root = d.path();
        let _a = other(&root.join("a.md"), 2, 10);
        let _b = other(&root.join("b.md"), 15, 10);
        // on a PC that is very busy the other program can stop with the file open
        let mut refused = 0;
        for n in 0..60 {
            let text = format!("v{n}\n");
            while let Err(e) = write(root, &[("a.md", Some(&text)), ("b.md", Some(&text))]) {
                refused += 1;
                assert!(e.contains("is open in another program") && refused <= 3, "{refused}: {e}");
            }
            assert_eq!([read(root, "a.md"), read(root, "b.md")], [text.clone(), text]);
        }
        clean(root);
    }

    /// The wait for an open file is not a wait with the writer lock: a write to
    /// another file is done while it lasts. That write is made in the middle of
    /// the wait, which goes on only after it, so a slow PC changes nothing: with
    /// the lock held it could not end at all.
    #[test]
    fn other_writes_go_on_while_a_write_waits_for_an_open_file() {
        fn notes(fx: &common::Fx, id: &str, text: &str) -> Result<serde_json::Value, String> {
            let c = common::hr();
            let o = seogo::write::Opts { caller: &c, tool: "node_update", dry_run: false, confirm: None, date: None };
            let docs = serde_json::json!({ "NOTES.md": text }).as_object().unwrap().clone();
            // not the limit of a server: this is not about how fast the PC is
            let gate = seogo::accept::Gate::new(Duration::from_secs(60));
            seogo::accept::within(gate, || seogo::write::node_update(&fx.ws, id, None, serde_json::Map::new(), docs, &o))
        }
        // the library, and a tool
        for tool in [false, true] {
            let fx = Rc::new(common::fixture());
            for f in ["a.md", "b.md"] {
                fx.write(f, "old\n");
            }
            let waits = |fx: &common::Fx| if tool { notes(fx, "0001", "waits\n") } else { write(fx.root(), &[("a.md", Some("waits\n"))]) };
            let goes_on = move |fx: &common::Fx| if tool { notes(fx, "0003", "goes on\n") } else { write(fx.root(), &[("b.md", Some("goes on\n"))]) };
            let page = if tool { "people/0001-ada/NOTES.md" } else { "a.md" };
            let old = fx.read(page);
            let open = open(&fx.root().join(page)).unwrap();
            let done = Rc::new(Cell::new(false));
            let (also, other) = (done.clone(), fx.clone());
            txn::fault::on("txn_waits", move || {
                let fx: &common::Fx = &other;
                std::thread::scope(|s| s.spawn(|| goes_on(fx)).join()).unwrap().expect("a write to another file");
                also.set(true);
            });
            let e = waits(&fx).unwrap_err();
            assert!(e.contains("is open in another program") && e.contains("nothing was written"), "{e}");
            assert!(done.get(), "the write did not wait without the lock (tool: {tool}): {e}");
            assert_eq!(fx.read(page), old);
            if !tool {
                assert_eq!(fx.read("b.md"), "goes on\n");
            }
            drop(open);
            waits(&fx).unwrap();
            assert_eq!(fx.read(page), "waits\n");
            assert!(txn::leftovers(fx.root()).is_empty());
        }
    }

    /// The file is closed when the write looks and open again once it has the
    /// lock: it lets go of the lock, waits, and is done after all. The file is
    /// closed again only after another write was done meanwhile.
    #[test]
    fn a_file_opened_while_the_write_waits_for_the_lock_is_waited_for() {
        // Err: the write gave up before it waited without the lock
        fn once() -> Result<(), String> {
            let d = folder();
            let root = d.path();
            let (a, dir) = (root.join("a.md"), root.to_path_buf());
            let opened = Rc::new(RefCell::new(None));
            let done = Rc::new(Cell::new(false));
            let to_open = opened.clone();
            txn::fault::on("txn_lock", move || *to_open.borrow_mut() = Some(open(&a).unwrap()));
            let (also, to_close) = (done.clone(), opened.clone());
            txn::fault::on("txn_waits", move || {
                std::thread::scope(|s| s.spawn(|| write(&dir, &[("b.md", Some("meanwhile\n"))])).join()).unwrap().expect("a write to another file");
                also.set(true);
                drop(to_close.borrow_mut().take());
            });
            let r = write(root, &[("a.md", Some("seogo\n"))]);
            if !done.get() {
                let e = r.unwrap_err();
                assert!(opened.borrow().is_some() && e.contains("is open in another program") && e.contains("nothing was written"), "{e}");
                return Err(e);
            }
            r.unwrap();
            assert_eq!([read(root, "a.md"), read(root, "b.md")], ["seogo\n", "meanwhile\n"]);
            clean(root);
            Ok(())
        }
        // a PC that stands still for the whole time a write waits says nothing;
        // a thread each, for the steps of the last try that were not reached
        let tries: Vec<_> = (0..5).map(|_| std::thread::spawn(once).join().unwrap()).take_while(Result::is_err).collect();
        assert!(tries.len() < 5, "the write never waited without the lock: {tries:?}");
    }

    /// Do `f` between the last comparison of the first file and its rename (or
    /// removal), with what that returns for a program that saves it just then.
    fn save_at_the_swap(path: &Path) -> std::sync::mpsc::Receiver<(Option<i32>, String)> {
        let (tx, rx) = std::sync::mpsc::channel();
        let path = path.to_path_buf();
        txn::fault::on("txn_swap", move || {
            let saved = std::fs::write(&path, "by hand\n").map_or_else(|e| e.raw_os_error(), |()| None);
            tx.send((saved, std::fs::read_to_string(&path).unwrap())).unwrap();
        });
        rx
    }

    /// A save after the comparison cannot get lost: the program that saves is
    /// told that the file is in use. Reading goes on.
    #[test]
    fn nobody_can_save_between_the_comparison_and_the_rename() {
        const IN_USE: Option<i32> = Some(32);
        for text in [Some("seogo\n"), None] {
            let d = folder();
            let root = d.path();
            let saved = save_at_the_swap(&root.join("a.md"));
            write(root, &[("a.md", text)]).unwrap();
            assert_eq!(saved.recv().unwrap(), (IN_USE, "old\n".into()));
            assert_eq!(read(root, "a.md"), text.unwrap_or("(none)"));
            std::fs::write(root.join("a.md"), "by hand\n").unwrap();
            clean(root);
        }
        // the same when a file is put back, or a new one taken away
        for (file, old) in [("a.md", "old\n"), ("new.md", "(none)")] {
            let d = folder();
            let root = d.path();
            let (put_back, b) = (std::rc::Rc::new(std::cell::RefCell::new(None)), root.join("b.md"));
            let (keep, path) = (put_back.clone(), root.join(file));
            before_file(1, move || {
                *keep.borrow_mut() = Some(save_at_the_swap(&path));
                std::fs::write(b, "by hand\n").unwrap();
            });
            write(root, &[(file, Some("seogo\n")), ("b.md", Some("seogo\n"))]).unwrap_err();
            let saved = put_back.borrow_mut().take().unwrap();
            assert_eq!(saved.recv().unwrap(), (IN_USE, "seogo\n".into()));
            assert_eq!([read(root, file), read(root, "b.md")], [old, "by hand\n"]);
            clean(root);
        }
    }

    /// A program that keeps a file open for writing, but lets it be replaced, is
    /// waited for only a moment.
    #[test]
    fn a_file_open_for_writing_is_replaced_when_it_may_be() {
        let d = folder();
        let root = d.path();
        let open = std::fs::OpenOptions::new().append(true).share_mode(7).open(root.join("a.md")).unwrap();
        for text in [Some("seogo\n"), None] {
            write(root, &[("a.md", text)]).unwrap();
            assert_eq!(read(root, "a.md"), text.unwrap_or("(none)"));
        }
        drop(open);
        clean(root);
    }

    /// Opened when the write has the lock already and has looked: it still ends
    /// before anything is replaced or logged.
    #[test]
    fn a_file_opened_after_the_last_look_with_the_lock_stops_the_write_in_time() {
        let d = folder();
        let root = d.path();
        let (tx, rx) = std::sync::mpsc::channel();
        let b = root.join("b.md");
        txn::fault::on("txn_staged", move || tx.send(open(&b).unwrap()).unwrap());
        let e = write(root, &[("a.md", Some("seogo\n")), ("b.md", Some("seogo\n"))]).unwrap_err();
        assert!(e.contains("b.md is open in another program") && e.contains("nothing was written"), "{e}");
        assert_eq!([read(root, "a.md"), read(root, "b.md")], ["old\n", "old\n"]);
        assert!(!root.join(LOG).exists(), "nothing happened, so nothing is logged");
        clean(root);
        drop(rx.recv().unwrap());
        write(root, &[("a.md", Some("next\n")), ("b.md", Some("next\n"))]).unwrap();
    }

    /// A file that may not be replaced (here: read-only) is not one that is open:
    /// the answer, the state and the next write all say so, until it may be.
    #[test]
    fn a_file_that_may_not_be_put_back_needs_a_person() {
        fn read_only(p: &Path, on: bool) {
            let mut m = std::fs::metadata(p).unwrap().permissions();
            m.set_readonly(on);
            std::fs::set_permissions(p, m).unwrap();
        }
        let d = folder();
        let root = d.path();
        let (a, b) = (root.join("a.md"), root.join("b.md"));
        before_file(1, move || {
            read_only(&a, true);
            std::fs::write(b, "by hand\n").unwrap();
        });
        let e = write(root, &[("a.md", Some("seogo\n")), ("b.md", Some("seogo\n"))]).unwrap_err();
        assert!(e.contains("rollback incomplete (a.md: ") && !e.contains("is open in another program"), "{e}");
        let stuck = || matches!(&txn::leftover_status(root, &[])[0].1, Leftover::NeedsPerson(w) if w.contains("a.md could not be put back"));
        assert!(stuck(), "{:?}", txn::leftover_status(root, &[]));
        assert!(write(root, &[("c.md", Some("next\n"))]).unwrap_err().contains("a.md"));
        // open as well: that passes, the rest does not
        read_only(&root.join("a.md"), false);
        let o = open(&root.join("a.md")).unwrap();
        write(root, &[("c.md", Some("next\n"))]).unwrap();
        assert_eq!(txn::leftover_status(root, &[])[0].1, Leftover::Recoverable);
        drop(o);
        write(root, &[("c.md", Some("last\n"))]).unwrap();
        assert_eq!([read(root, "a.md"), read(root, "b.md"), read(root, "c.md")], ["old\n", "by hand\n", "last\n"]);
        clean(root);
    }

    /// a.md is replaced, then opened by somebody, and the write fails at b.md.
    fn half_undone(root: &Path) -> std::fs::File {
        let (tx, rx) = std::sync::mpsc::channel();
        let (a, b) = (root.join("a.md"), root.join("b.md"));
        before_file(1, move || {
            tx.send(open(&a).unwrap()).unwrap();
            std::fs::write(b, "by hand\n").unwrap();
        });
        let e = write(root, &[("a.md", Some("seogo\n")), ("b.md", Some("seogo\n")), ("d.md", Some("seogo\n"))]).unwrap_err();
        assert!(e.contains("rollback incomplete (a.md is open in another program"), "{e}");
        assert_eq!([read(root, "a.md"), read(root, "b.md"), read(root, "d.md")], ["seogo\n", "by hand\n", "(none)"]);
        assert_eq!(txn::leftover_status(root, &[])[0].1, Leftover::Recoverable);
        rx.recv().unwrap()
    }

    fn notes(root: &Path) -> Vec<bool> {
        read(root, LOG).lines().map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap()).filter_map(|v| v["complete"].as_bool()).collect()
    }

    /// What could not be put back is put back by a later write. Until then other
    /// files can be written, and nobody's edit is touched.
    #[test]
    fn an_unfinished_rollback_is_finished_later() {
        let d = folder();
        let root = d.path();
        let open = half_undone(root);
        std::fs::write(root.join("b.md"), "by hand, again\n").unwrap();
        for text in ["one\n", "two\n"] {
            write(root, &[("c.md", Some(text))]).unwrap();
        }
        let e = write(root, &[("a.md", Some("two\n"))]).unwrap_err();
        assert!(e.contains("nothing was written") && e.contains("is open in another program"), "{e}");
        assert_eq!((read(root, "a.md").as_str(), txn::leftovers(root).len()), ("seogo\n", 1));
        drop(open);
        // planned on the content that is taken back
        let e = write(root, &[("a.md", Some("two\n"))]).unwrap_err();
        assert!(e.starts_with("conflict: a.md"), "{e}");
        write(root, &[("a.md", Some("two\n"))]).unwrap();
        assert_eq!([read(root, "a.md"), read(root, "b.md"), read(root, "c.md")], ["two\n", "by hand, again\n", "two\n"]);
        clean(root);
        assert_eq!(notes(root), [false, true], "noted once when it failed and once when it was done");
    }

    /// The audit log could not take the note that the write failed: the next write
    /// adds it, also while the file is still open. Without it the write counts as done.
    #[test]
    fn a_missing_note_of_an_unfinished_rollback_is_added() {
        let d = folder();
        let root = d.path();
        txn::fault::set("rollback_note");
        let _open = half_undone(root);
        assert_eq!(notes(root), Vec::<bool>::new());
        for text in ["one\n", "two\n"] {
            write(root, &[("c.md", Some(text))]).unwrap();
            assert_eq!(notes(root), [false]);
        }
    }

    /// Somebody edits the file before it could be put back: it stays, and a
    /// person has to look. Putting the old text back is enough, too.
    #[test]
    fn an_edit_during_an_unfinished_rollback_needs_a_person() {
        for (text, delete) in [("by hand\n", true), ("old\n", false)] {
            let d = folder();
            let root = d.path();
            drop(half_undone(root));
            std::fs::write(root.join("a.md"), "by hand\n").unwrap();
            let e = write(root, &[("c.md", Some("next\n"))]).unwrap_err();
            assert!(e.contains("a.md: changed after the transaction") && e.contains("its old content is the file 0"), "{e}");
            assert!(matches!(&txn::leftover_status(root, &[])[0].1, Leftover::NeedsPerson(w) if w.contains("a.md was changed")));
            assert_eq!([read(root, "a.md"), read(root, "b.md"), read(root, "c.md")], ["by hand\n", "by hand\n", "old\n"]);
            std::fs::write(root.join("a.md"), text).unwrap();
            if delete {
                std::fs::remove_dir_all(&txn::leftovers(root)[0]).unwrap();
            }
            write(root, &[("c.md", Some("next\n"))]).unwrap();
            assert_eq!([read(root, "a.md"), read(root, "c.md")], [text, "next\n"]);
            clean(root);
        }
    }

    /// `seogo commit` waits for it instead of asking a person.
    #[test]
    fn commit_does_not_take_a_half_undone_write() {
        let fx = common::fixture();
        let root = fx.root();
        for f in ["a.md", "b.md"] {
            fx.write(f, "old\n");
        }
        let open = half_undone(root);
        let r = seogo::commit::commit(&fx.ws, false).unwrap();
        assert!(r["ok"] == false && r["error"].as_str().unwrap().contains("once no other program has its files open"), "{r}");
        drop(open);
        let _ = seogo::commit::commit(&fx.ws, false);
        assert_eq!((fx.read("a.md").as_str(), txn::leftovers(root).len()), ("old\n", 0));
    }
}
