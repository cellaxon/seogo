//! Wiki writes that a server answers first and saves later.

mod common;
#[path = "common/running.rs"]
mod running;

use running::*;
use seogo::saver::{self, PATIENCE, Saver, Settings};
use seogo::store::Workspace;
use seogo::txn::fault;
use seogo::wiki::{self, PageEdit, PageMove, WriteOpts};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const LONG: Duration = Duration::from_secs(3600);

/// A workspace whose writes are answered first, or one as it always was.
fn open(root: &Path, later: bool) -> (Arc<Workspace>, Option<Arc<Saver>>) {
    let ws = Arc::new(Workspace::open(root, None).unwrap());
    let s = later.then(|| Saver::start(&ws, Settings { quiet: LONG, max_delay: LONG, dir: None }, true).unwrap());
    (ws, s)
}

/// Times of the wiki log are the same: what is compared was written at different ones.
fn timeless(text: &str) -> String {
    let whole = regex::Regex::new(r"- [0-9]{4}-[0-9]{2}-[0-9]{2} [0-9]{2}:[0-9]{2} ").unwrap();
    // (a snippet of a search may begin or end within one)
    let begin = regex::Regex::new(r"\u{2026}[-0-9: ]*[0-9] ([a-z]+ \[)").unwrap();
    let end = regex::Regex::new(r"- [0-9]{4}-[-0-9: ]*\u{2026}").unwrap();
    let text = whole.replace_all(text, "- 2026-01-02 08:19 ");
    end.replace_all(&begin.replace_all(&text, "\u{2026}$1"), "- \u{2026}").into_owned()
}

/// Two that were written one after the other, with the next minute in between.
#[test]
fn the_time_of_a_line_does_not_count() {
    for (a, b) in [
        ("- 2027-01-02 07:02 create [A](a.md)", "- 2027-01-02 07:03 create [A](a.md)"),
        ("\u{2026}02 create [A](a.md)", "\u{2026}03 create [A](a.md)"),
        ("[A](a.md) - 2027-01-02 07:02\u{2026}", "[A](a.md) - 2027-01-02 07:03\u{2026}"),
    ] {
        assert_eq!(timeless(a), timeless(b));
    }
    assert_ne!(timeless("\u{2026}02 create [A](a.md)"), timeless("\u{2026}02 create [B](a.md)"));
    assert_ne!(timeless("\u{2026}02 create [A](a.md)"), timeless("\u{2026}02 update [A](a.md)"));
    assert_ne!(timeless("It costs 40\u{2026}"), timeless("It costs 99\u{2026}"));
}

/// The files of the wiki.
fn files(root: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut dirs = vec![root.join("wiki")];
    while let Some(d) = dirs.pop() {
        for p in std::fs::read_dir(d).unwrap().map(|e| e.unwrap().path()) {
            if p.is_dir() {
                dirs.push(p);
            } else {
                out.insert(seogo::util::rel(root, &p), timeless(&std::fs::read_to_string(&p).unwrap()));
            }
        }
    }
    out
}

fn o(caller: &seogo::perms::Caller) -> WriteOpts<'_> {
    WriteOpts { caller, dry_run: false, confirm: None }
}

type Answer = std::thread::JoinHandle<Result<Value, String>>;

/// A write of a request, on its own thread, that has come as far as the writer lock.
/// It goes on when told.
fn request(ws: &Arc<Workspace>) -> (std::sync::mpsc::Sender<()>, Answer) {
    let ((tx, there), (go, goes)) = (std::sync::mpsc::channel(), std::sync::mpsc::channel());
    let ws = ws.clone();
    let w = std::thread::spawn(move || {
        fault::on("writer_lock", move || {
            tx.send(()).unwrap();
            goes.recv().unwrap();
        });
        // not the limit of a server: on a slow PC the lock may be taken for longer
        let gate = seogo::accept::Gate::new(Duration::from_secs(60));
        seogo::accept::within(gate, || wiki::page_update(&ws, "Alpha", "# Alpha\n\nLate.\n", &o(&common::hr())))
    });
    there.recv().unwrap();
    (go, w)
}

fn later() -> Settings {
    Settings { quiet: LONG, max_delay: LONG, dir: None }
}

/// The write was refused; sent again it is there once.
fn refused_and_again(ws: &Workspace, s: &Saver, root: &Path, first: Result<Value, String>) {
    let e = first.unwrap_err();
    assert!(e.starts_with("not_accepted: ") && e.contains("took over"), "{e}");
    let lines = || files(root).get("wiki/log.md").map_or(0, |t| t.matches("update [Alpha](").count());
    let before = lines();
    assert_eq!(s.flush(ws, PATIENCE)["saved"], 0);
    assert!(!files(root)["wiki/pages/alpha.md"].contains("Late."));
    assert_eq!(wiki::page_update(ws, "Alpha", "# Alpha\n\nLate.\n", &o(&common::hr())).unwrap()["status"], "accepted");
    assert_eq!(s.flush(ws, PATIENCE)["saved"], 1);
    assert_eq!(lines(), before + 1);
}

/// The server begins to answer first while a write waits for the lock.
#[test]
fn a_write_that_waited_while_the_server_took_over_is_refused() {
    let fx = common::fixture();
    let (ws, _) = open(fx.root(), false);
    ws.snapshot().unwrap();
    let (go, w) = request(&ws);
    let s = Saver::start(&ws, later(), true).unwrap();
    go.send(()).unwrap();
    refused_and_again(&ws, &s, fx.root(), w.join().unwrap());
}

/// It has the log and the others cannot see that yet: nobody writes in between.
#[test]
fn nobody_writes_between_the_log_and_the_server_that_has_it() {
    let fx = common::fixture();
    let (ws, _) = open(fx.root(), false);
    ws.snapshot().unwrap();
    let (go, w) = request(&ws);
    fault::on("log_taken", move || {
        go.send(()).unwrap();
        // time to write, if it may
        std::thread::sleep(Duration::from_millis(700));
    });
    let s = Saver::start(&ws, later(), true).unwrap();
    refused_and_again(&ws, &s, fx.root(), w.join().unwrap());
}

/// It begins while a write is planned, and answers another one: both are there.
#[test]
fn a_write_planned_while_the_server_took_over_is_planned_again() {
    let fx = common::fixture();
    let (ws, _) = open(fx.root(), false);
    let ws2 = ws.clone();
    fault::on("planned", move || {
        let other = move || {
            Saver::start(&ws2, later(), true).unwrap();
            let v = wiki::page_update(&ws2, "Beta", "# Beta\n\nFirst.\n", &o(&common::hr())).unwrap();
            assert_eq!(v["status"], "accepted");
        };
        std::thread::spawn(other).join().unwrap();
    });
    let v = wiki::page_update(&ws, "Alpha", "# Alpha\n\nLate.\n", &o(&common::hr())).unwrap();
    assert_eq!(v["status"], "accepted", "{v}");
    assert_eq!(ws.saver().unwrap().flush(&ws, PATIENCE)["ok"], true);
    let now = files(fx.root());
    assert!(now["wiki/pages/alpha.md"].contains("Late.") && now["wiki/pages/beta.md"].contains("First."));
    let of = |t: &str| now["wiki/log.md"].matches(t).count();
    assert_eq!((of("update [Alpha]("), of("update [Beta](")), (1, 1), "{}", now["wiki/log.md"]);
}

const STEPS: usize = 9;

/// One write after another, each kind at least once.
fn step(ws: &Workspace, n: usize) -> Result<Value, String> {
    let c = common::hr();
    let o = o(&c);
    match n {
        1 => wiki::page_create(ws, "Delta Plan", "# Delta\n\nLinks to [[Alpha]] and [beta](beta.md).", None, &o),
        2 => {
            wiki::page_update(ws, "Alpha", "---\ntitle: Alpha\nupdated: 2026-01-01\n---\n\n# Alpha\n\nSee [the plan](delta-plan.md) and [[Delta Plan]].\n", &o)
        }
        3 => wiki::page_move(ws, "Delta Plan", &PageMove { dir: Some("plans"), slug: Some("delta"), ..Default::default() }, &o),
        4 => wiki::ingest(ws, "Market Note", "raw text 42%", Some("https://example.com"), &o),
        5 => wiki::page_update(ws, "Beta", "# Beta two\n\nFrom [the note](../raw/none.md), about [[Delta Plan]].\n", &o),
        6 => wiki::page_archive(ws, "Gamma", "superseded", &o),
        7 => wiki::page_update_with(ws, "Delta Plan", &PageEdit { text: "No heading.", expect_sha: None, body_only: true, refresh_updated: true }, &o),
        8 => wiki::page_move(ws, "Delta Plan", &PageMove { slug: Some("delta-plan"), ..Default::default() }, &o),
        9 => wiki::page_create(ws, "Delta", "A second one.", None, &o),
        _ => unreachable!(),
    }
}

/// Texts dropped from memory after every write: the next one starts from the
/// right text, and one that waits is still seen.
#[test]
fn dropping_texts_between_writes_changes_nothing() {
    let (a, b, c) = (common::fixture(), common::fixture(), common::fixture());
    let (keeps, _) = open(a.root(), false);
    let (now, _) = open(b.root(), false);
    let (later, s) = open(c.root(), true);
    let seen = |ws: &Workspace| -> Vec<String> {
        let list = wiki::page_list(ws, None).unwrap();
        let of = |p: &Value| wiki::page_get(ws, p["path"].as_str().unwrap()).unwrap().to_string();
        // (the log is compared as a file: here its hash is there too)
        let mut out: Vec<String> = list["pages"].as_array().unwrap().iter().filter(|p| p["path"] != "wiki/log.md").map(of).collect();
        out.push(wiki::lint_ws(ws, 100).unwrap().to_string());
        out.extend(["alpha", "delta", "from"].map(|t| seogo::tools::search(ws, t, None, None, 50).unwrap().to_string()));
        out.iter().map(|t| timeless(t)).collect()
    };
    let before = files(c.root());
    for n in 1..=STEPS {
        step(&keeps, n).unwrap();
        for ws in [&now, &later] {
            ws.let_go(Duration::ZERO);
            step(ws, n).unwrap();
            ws.let_go(Duration::ZERO);
        }
        assert_eq!(files(b.root()), files(a.root()), "{n}");
        assert_eq!(seen(&now), seen(&keeps), "{n}");
        // a raw source is a page here, and an index made later has it already
        if n < 4 {
            assert_eq!(seen(&later), seen(&keeps), "{n}, waiting");
        }
    }
    assert_eq!(files(c.root()), before);
    assert_eq!(s.unwrap().flush(&later, PATIENCE)["saved"], STEPS);
    later.let_go(Duration::ZERO);
    assert_eq!(files(c.root()), files(a.root()));
    assert_eq!(seen(&later), seen(&keeps));
}

#[test]
fn both_ways_of_answering_leave_the_same_wiki() {
    both_ways(false);
}

/// The same where `git checkout` wrote the files with CRLF: none has both kinds
/// of line ends afterwards.
#[test]
fn both_ways_of_answering_keep_the_line_ends() {
    both_ways(true);
}

fn with_crlf(fx: &common::Fx) {
    for p in files(fx.root()).into_keys() {
        fx.write(&p, &fx.read(&p).replace("\r\n", "\n").replace('\n', "\r\n"));
    }
}

fn both_ways(crlf: bool) {
    let (a, b, c) = (common::fixture(), common::fixture(), common::fixture());
    if crlf {
        fn log(fx: &common::Fx) {
            fx.write("wiki/log.md", "# Log\n\n- 2026-01-01 create [Beta](pages/beta.md)\n");
        }
        for fx in [&a, &b, &c] {
            log(fx);
            with_crlf(fx);
        }
    }
    let (now, _) = open(a.root(), false);
    let (once, s) = open(b.root(), true);
    let (each, t) = open(c.root(), true);
    let before = files(b.root());
    for n in 1..=STEPS {
        let want = step(&now, n).unwrap();
        for ws in [&once, &each] {
            let mut got = step(ws, n).unwrap();
            assert_eq!((&got["status"], &got["saved"], got["op"].is_string()), (&json!("accepted"), &json!(false), true), "{n}: {got}");
            for k in ["status", "saved", "op"] {
                got.as_object_mut().unwrap().remove(k);
            }
            let paths = |v: &Value| v["changed"].as_array().unwrap().iter().map(|f| f["path"].clone()).collect::<Vec<_>>();
            assert_eq!(paths(&got), paths(&want), "{n}");
            got["changed"] = want["changed"].clone();
            assert_eq!(got, want, "{n}");
            if n == 4 {
                // a raw source is a page here, and an index made later has it already
                continue;
            }
            assert_eq!(wiki::page_list(ws, None).unwrap(), wiki::page_list(&now, None).unwrap(), "{n}");
            // what everybody sees is what the other way has in its files
            for (p, text) in files(a.root()) {
                let seen = ws.read_file(&p).unwrap().map(|t| timeless(&String::from_utf8(t).unwrap()));
                assert_eq!(seen.as_deref(), Some(text.as_str()), "{n}: {p}");
            }
            // the check that was left out would have found nothing
            assert_eq!(ws.snapshot().unwrap().graph.load_errors, now.snapshot().unwrap().graph.load_errors);
        }
        let f = t.as_ref().unwrap().flush(&each, PATIENCE);
        assert_eq!(f["ok"], true, "{n}: {f}");
        assert_eq!(files(c.root()), files(a.root()), "saved after step {n}");
    }
    assert_eq!(files(b.root()), before);
    assert_eq!(s.unwrap().flush(&once, PATIENCE)["saved"], STEPS);
    assert_eq!(files(b.root()), files(a.root()));
    if crlf {
        for (p, t) in files(b.root()).iter().filter(|(p, _)| before.contains_key(*p)) {
            assert!(t.contains("\r\n") && t.matches("\r\n").count() == t.matches('\n').count(), "{p}: {t:?}");
        }
    }
    // one entry per write, in order, that names the same files
    let audit = |fx: &common::Fx| -> Vec<(Value, Value, Value)> {
        stayed(&fx.read(".seogo/local/audit.jsonl")).iter().map(|e| (e["tool"].clone(), e["targets"].clone(), e["actor"].clone())).collect()
    };
    assert_eq!(audit(&a), audit(&b));
    assert_eq!(audit(&a), audit(&c));
}

/// Every tool that reads, with what it says about the whole workspace.
fn all_reads(fx: &common::Fx) -> Vec<(String, Value)> {
    let mut asks = vec![
        ("wiki_page_list".to_string(), json!({})),
        ("wiki_lint".into(), json!({})),
        ("workspace_check".into(), json!({})),
        ("node_query".into(), json!({"type": "page"})),
        ("node_search".into(), json!({"text": "plan"})),
        ("node_search".into(), json!({"text": "superseded"})),
        ("node_get".into(), json!({"id": "wiki/pages/alpha"})),
        ("node_related".into(), json!({"id": "wiki/pages/alpha"})),
        ("context_bundle".into(), json!({"name": "wiki", "id": "Dev"})),
        ("wiki_page_get".into(), json!({"id": "wiki/pages/delta-plan"})),
    ];
    for p in ["Alpha", "Beta", "Gamma", "Delta Plan", "Delta", "wiki/index", "wiki/log"] {
        asks.push(("wiki_page_get".into(), json!({"id": p})));
        if p != "wiki/index" {
            asks.push(("wiki_history".into(), json!({"id": p})));
        }
    }
    let ask = |(tool, args): (String, Value)| {
        let (code, mut v, err) = call(fx, &tool, &args, &[]);
        // this one was moved away
        assert_eq!(code, i32::from(args["id"] == "wiki/pages/delta-plan"), "{tool} {args}: {v} {err}");
        for k in ["elapsed_ms", "snapshot_stale", "pending_changes", "snapshot_loaded_at", "load_ms"] {
            v.as_object_mut().map(|o| o.remove(k));
        }
        if let Some(t) = v.as_str() {
            v = json!(t.lines().filter(|l| !l.starts_with("<!-- seogo: snapshot_stale")).collect::<Vec<_>>());
        }
        (format!("{tool} {args}"), v)
    };
    asks.into_iter().map(ask).collect()
}

/// Whatever reads a wiki file past the answered writes says something else
/// before they are saved than after.
#[test]
fn every_tool_sees_an_answered_page_as_if_it_were_in_its_file() {
    let fx = early();
    let bundle = "\n[[bundles]]\nname = \"wiki\"\ntarget = \"room\"\n[[bundles.cases]]\npick = true\npick_docs = [\"wiki/pages/alpha.md\", \"wiki/pages/plans/delta-plan.md\", \"wiki/index.md\", \"wiki/log.md\"]\n";
    fx.write("seogo.toml", &(fx.read("seogo.toml") + bundle));
    let (_s, _) = serve(&fx);
    let before = files(fx.root());
    let ok = |tool: &str, args: Value| {
        let (code, v, err) = call(&fx, tool, &hr(&fx, args), &[]);
        assert_eq!((code, &v["status"]), (0, &json!("accepted")), "{tool}: {v} {err}");
        v
    };
    ok("wiki_page_create", json!({"title": "Delta Plan", "text": "Links to [[Alpha]] and [beta](beta.md). Cost: 40%."}));
    ok("wiki_page_update", json!({"id": "Alpha", "text": "# Alpha\n\nThe [plan](delta-plan.md) and [[Gamma]]."}));
    ok("wiki_page_move", json!({"id": "Delta Plan", "dir": "plans"}));
    let raw = ok("wiki_ingest", json!({"title": "Market Note", "text": "raw 42%"}));
    let link = format!("# Beta\n\nFrom [the note]({}) in [its folder](../raw).", raw["raw_path"].as_str().unwrap().replace("wiki/", "../"));
    ok("wiki_page_update", json!({"id": "Beta", "text": link}));
    ok("wiki_page_archive", json!({"id": "Gamma", "reason": "superseded"}));
    ok("wiki_page_create", json!({"title": "Delta", "text": "A second one."}));
    let waiting = all_reads(&fx);
    assert_eq!(files(fx.root()), before, "nothing is in a file yet");
    let text = serde_json::to_string(&waiting).unwrap();
    assert!(text.contains("A second one.") && text.contains("wiki/pages/plans/delta-plan.md"), "{text}");
    let (_, f, _) = call(&fx, "workspace_flush", &json!({}), &[]);
    assert_eq!((&f["ok"], &f["saved"]), (&json!(true), &json!(7)), "{f}");
    assert_ne!(files(fx.root()), before);
    for (was, is) in waiting.into_iter().zip(all_reads(&fx)) {
        assert_eq!(was, is);
    }
}

/// The same question to the source: wiki.rs reads files in one place only, the
/// load, whose reads are covered by the answered writes. Only what a sync puts
/// right is as the files are: it is for a commit.
#[test]
fn the_wiki_reads_no_file_by_itself() {
    let src = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/wiki.rs")).unwrap();
    let mut rest = src.clone();
    for f in ["pub fn load_pages(", "pub(crate) fn index_again(", "pub(crate) fn log_again("] {
        let (_, body) = src.split_once(f).unwrap();
        rest = rest.replace(body.split_once("\n}\n").unwrap().0, "");
    }
    for past in ["std::fs", "read_text(", "Plan::read", ".exists()", ".is_file()", ".is_dir()", "File::open", "&ws.root,", "&ws.root)"] {
        let found: Vec<&str> = rest.lines().filter(|l| l.replace("ws.exists(", "").replace("resolve::of_file(&ws.root,", "").contains(past)).collect();
        assert!(found.is_empty(), "{past}: {found:?}");
    }
}

#[test]
fn a_page_that_is_more_than_a_page_is_checked_before_the_answer() {
    let more = "\n[[types]]\nname = \"plan\"\nrequire_all_sources = true\n[[types.sources]]\nkind = \"files\"\npattern = \"wiki/pages/plan-*.md\"\n[[types.sources]]\nkind = \"records\"\npath = \"plans.jsonl\"\nkey = \"id\"\n";
    let mut said = Vec::new();
    for later in [false, true] {
        let fx = common::fixture();
        fx.write("plans.jsonl", "");
        fx.write("seogo.toml", &(fx.read("seogo.toml") + more));
        let (ws, _s) = open(fx.root(), later);
        let c = common::hr();
        said.push(wiki::page_create(&ws, "Plan A", "x", None, &o(&c)).unwrap_err());
        assert_eq!(wiki::page_create(&ws, "Other", "x", None, &o(&c)).unwrap()["ok"], true);
        assert!(!wiki::page_list(&ws, None).unwrap().to_string().contains("plan-a"));
    }
    assert_eq!(said[0], said[1]);
    assert!(said[0].contains("verification failed"), "{}", said[0]);
}

/// The check that is left out for pages would never have said no.
#[test]
fn no_text_of_a_page_is_refused_only_by_the_full_check() {
    let (a, b) = (common::fixture(), common::fixture());
    let ((now, _), (later, _s)) = (open(a.root(), false), open(b.root(), true));
    let c = common::hr();
    let texts = [
        "",
        "---\n: : [\n---\n\n# Broken front matter\n",
        "---\nid: 0001\ntype: person\nstatus: [a, b]\n---\n",
        "---\nnever closed\n",
        "{\"op\": \"create\", \"id\": \"0001\"}\n",
        "[[Alpha]] [[nobody]] [x](../../../out.md) [y](/people/0001-ada/PROFILE.md) [z](%zz.md)\n",
        "# Alpha\n\n```\n# Beta\n",
        "\u{0}\u{feff}\u{2028} | a | b |\r\n|---|\r\n",
        "password: hunter2hunter2\n",
    ];
    for (i, text) in texts.iter().enumerate() {
        let all = |ws: &Workspace| {
            let page = format!("Odd {i}");
            let of = |r: Result<Value, String>| r.map(|v| v["ok"].clone());
            let made = [
                of(wiki::page_update(ws, "Beta", text, &o(&c))),
                of(wiki::page_create(ws, &page, text, None, &o(&c))),
                of(wiki::page_move(ws, "Beta", &PageMove { slug: Some("beta-2"), ..Default::default() }, &o(&c))),
                of(wiki::page_move(ws, "wiki/pages/beta-2", &PageMove { slug: Some("beta"), ..Default::default() }, &o(&c))),
            ];
            (made, ws.snapshot().unwrap().graph.load_errors.clone(), wiki::page_list(ws, None).unwrap())
        };
        assert_eq!(all(&later), all(&now), "{text:?}");
    }
}

/// What a person changed goes into git by their hand only.
#[test]
fn a_page_that_was_put_together_is_not_committed() {
    let fx = common::fixture();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git").args(args).current_dir(fx.root()).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).to_string()
    };
    fx.write(ALPHA, "# Alpha\n\nfirst\n\nmiddle\n\nlast\n");
    fx.write(".gitignore", "/.seogo/local/\n");
    git(&["init", "-q", "-b", "main"]);
    for (k, v) in [("user.name", "Test"), ("user.email", "test@example.com"), ("core.autocrlf", "false")] {
        git(&["config", k, v]);
    }
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "init"]);
    let (ws, s) = open(fx.root(), true);
    let s = s.unwrap();
    let c = common::hr();
    wiki::page_update(&ws, "Alpha", "# Alpha\n\nFIRST\n\nmiddle\n\nlast\n", &o(&c)).unwrap();
    wiki::page_create(&ws, "Delta Plan", "x", None, &o(&c)).unwrap();
    fx.write(ALPHA, "# Alpha\n\nfirst\n\nmiddle\n\nprivate\n");
    // it saves what waits first
    let r = seogo::write::commit(&ws, false).unwrap();
    assert_eq!(fx.read(ALPHA), "# Alpha\n\nFIRST\n\nmiddle\n\nprivate\n");
    let said = git(&["show", "--stat", "--format=", "HEAD"]);
    assert!(said.contains("delta-plan.md") && !said.contains("alpha.md"), "{r} {said}");
    assert!(r["skipped"].as_array().unwrap().iter().any(|s| s["path"] == ALPHA), "{r}");
    // the person commits it, seogo saves it again: what is new is seogo's alone
    let again = |text: &str| {
        git(&["commit", "-q", "-m", "mine", "--", ALPHA]);
        wiki::page_update(&ws, "Alpha", text, &o(&c)).unwrap();
        let r = seogo::write::commit(&ws, false).unwrap();
        assert!(git(&["show", "--format=", "HEAD"]).contains(&format!("+{}", text.lines().nth(2).unwrap())), "{r}");
        assert_eq!((git(&["show", &format!("HEAD:{ALPHA}")]), git(&["status", "--porcelain"])), (text.to_string(), String::new()), "{r}");
    };
    again("# Alpha\n\nOne\n\nmiddle\n\nprivate\n");
    // the same when no commit was tried after the texts were put together, and
    // seogo saves the page once more after that
    wiki::page_update(&ws, "Alpha", "# Alpha\n\nTwo\n\nmiddle\n\nprivate\n", &o(&c)).unwrap();
    fx.write(ALPHA, "# Alpha\n\nOne\n\nmiddle\n\nmore\n");
    assert_eq!(s.flush(&ws, PATIENCE)["ok"], true);
    assert_eq!(fx.read(ALPHA), "# Alpha\n\nTwo\n\nmiddle\n\nmore\n");
    wiki::page_update(&ws, "Alpha", "# Alpha\n\nThree\n\nmiddle\n\nmore\n", &o(&c)).unwrap();
    assert_eq!(s.flush(&ws, PATIENCE)["ok"], true);
    again("# Alpha\n\nFour\n\nmiddle\n\nmore\n");
}

/// The log says when a write was answered, not when it was saved.
#[test]
fn a_line_of_the_log_has_the_time_of_the_answer() {
    let fx = common::fixture();
    let (ws, s) = open(fx.root(), true);
    let s = s.unwrap();
    wiki::page_update(&ws, "Beta", "# Beta\n\nNew.\n", &o(&common::hr())).unwrap();
    s.stop(&ws, Duration::ZERO);
    ws.let_go(Duration::ZERO);
    // what the log of answered writes has is what will be saved
    let log = seogo::accept_place::mark(fx.root()).unwrap().unwrap().log;
    let line = seogo::accept_log::read(&log).unwrap().writes[0].write.clone();
    let at = line.at.clone();
    let said = line.files.iter().find_map(|f| match f {
        seogo::accept_log::FileOp::Line { line, .. } => Some(line.clone()),
        _ => None,
    });
    let said = said.unwrap();
    // (a minute may have begun between the two)
    let minute = |t: i64| seogo::util::rfc3339_of(std::time::UNIX_EPOCH + Duration::from_secs(t as u64))[..16].replace('T', " ");
    let t = seogo::util::rfc3339_secs(&at).unwrap();
    assert!([t, t - 60].iter().any(|t| said.contains(&format!("- {} update [Beta]", minute(*t)))), "{said} {at}");
    let (ws, s) = open(fx.root(), true);
    assert_eq!(s.unwrap().flush(&ws, PATIENCE)["saved"], 1);
    assert!(fx.read("wiki/log.md").contains(&said));
    assert_eq!(last_audit(fx.root())["accepted_at"], json!(at));
}

#[test]
fn an_approval_is_used_once_and_saving_does_not_spoil_it() {
    an_approval_is_used_once(&common::fixture());
}

/// The index waits as seogo makes it and is saved with the line ends of its file.
#[test]
fn an_approval_is_used_once_with_other_line_ends() {
    let fx = common::fixture();
    with_crlf(&fx);
    an_approval_is_used_once(&fx);
}

fn an_approval_is_used_once(fx: &common::Fx) {
    fx.write("seogo.toml", &fx.read("seogo.toml").replace("confirm = [", "confirm = [\"wiki_page_update\", "));
    let (ws, s) = open(fx.root(), true);
    let s = s.unwrap();
    let c = common::hr();
    // with a new title, which changes the index too
    let update = |confirm: Option<&str>| wiki::page_update(&ws, "Delta Plan", "# New Plan\n\nNew.\n", &WriteOpts { caller: &c, dry_run: false, confirm });
    wiki::page_create(&ws, "Delta Plan", "Old.", None, &o(&c)).unwrap();
    let asked = update(None).unwrap();
    let code = asked["confirm"].as_str().unwrap().to_string();
    assert!(asked["confirmation_required"].is_string(), "{asked}");
    // what waits is saved meanwhile: the plan is the same
    assert_eq!(s.flush(&ws, PATIENCE)["saved"], 1);
    assert!(update(Some(&code)).unwrap_err().contains("approve"));
    seogo::approval::approve(fx.root(), &code).unwrap();
    let file = std::fs::read_dir(fx.root().join(".seogo/local/approvals")).unwrap().next().unwrap().unwrap().path();
    let kept = std::fs::read(&file).unwrap();
    assert_eq!(update(Some(&code)).unwrap()["status"], "accepted");
    assert!(!file.exists());
    // killed between the answer and that: the log knows
    std::fs::write(&file, kept).unwrap();
    s.stop(&ws, Duration::ZERO);
    let (ws, s) = open(fx.root(), true);
    assert!(!file.exists());
    assert_eq!(s.unwrap().flush(&ws, PATIENCE)["saved"], 1);
    assert_eq!(fx.read("wiki/pages/delta-plan.md"), "# New Plan\n\nNew.\n");
}

#[test]
fn a_page_somebody_changed_meanwhile_stays_as_they_left_it() {
    let fx = common::fixture();
    let (ws, s) = open(fx.root(), true);
    let s = s.unwrap();
    let c = common::hr();
    wiki::page_create(&ws, "Delta Plan", "On its own.", None, &o(&c)).unwrap();
    wiki::page_update(&ws, "Beta", "# Beta\n\nSee [a](alpha.md).\n", &o(&c)).unwrap();
    // it changes three files: beta.md is one of them
    wiki::page_move(&ws, "Alpha", &PageMove { slug: Some("first"), ..Default::default() }, &o(&c)).unwrap();
    let mine = fx.read("wiki/pages/beta.md").replace("Back to", "By hand: back to");
    fx.write("wiki/pages/beta.md", &mine);
    let alpha = fx.read("wiki/pages/alpha.md");
    let f = s.flush(&ws, PATIENCE);
    assert_eq!((&f["ok"], &f["saved"], &f["set_aside"]), (&json!(true), &json!(1), &json!(2)), "{f}");
    assert_eq!((fx.read("wiki/pages/beta.md"), fx.read("wiki/pages/alpha.md")), (mine.clone(), alpha));
    assert!(!fx.root().join("wiki/pages/first.md").exists());
    // the index is of the pages there are, and the log of what was done
    let index = fx.read("wiki/index.md");
    assert!(index.contains("(pages/alpha.md)") && index.contains("(pages/delta-plan.md)") && !index.contains("first"), "{index}");
    assert!(fx.read("wiki/log.md").contains("create [Delta Plan]") && !fx.read("wiki/log.md").contains("move"));
    assert_eq!(wiki::page_get(&ws, "wiki/pages/beta").unwrap()["text"], mine);
    assert!(wiki::page_get(&ws, "wiki/pages/first").is_err());
    let index = wiki::page_get(&ws, "wiki/index").unwrap();
    assert_eq!(index["text"], fx.read("wiki/index.md"));
    // both texts are kept, and the ground they stood on
    let kept = saver::conflicts(fx.root());
    let all: String = std::fs::read_dir(&kept[0]).unwrap().map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap()).collect();
    assert_eq!((kept.len(), all.contains("See [a](first.md)."), all.contains("By hand"), all.contains("Back to [[Alpha]]")), (1, true, true, true), "{all}");
    // and the page can be written again
    wiki::page_update(&ws, "Beta", "# Beta\n\nBoth.\n", &o(&c)).unwrap();
    assert_eq!(s.flush(&ws, PATIENCE)["saved"], 1);
    assert_eq!(fx.read("wiki/pages/beta.md"), "# Beta\n\nBoth.\n");
}

const ALPHA: &str = "wiki/pages/alpha.md";

/// A long page, a change of its first line that waits, and a person's change.
fn both_change(ws: &Workspace, s: &Saver, person: impl Fn(&str) -> String) -> (String, String) {
    let c = common::hr();
    let base = "---\ntitle: Alpha\nupdated: 2026-01-01\n---\n\n# Alpha\n\nfirst\n\nmiddle\n\nlast\n";
    std::fs::write(ws.root.join(ALPHA), base).unwrap();
    wiki::page_update(ws, "Alpha", &base.replace("first", "FIRST"), &o(&c)).unwrap();
    let mine = person(base);
    std::fs::write(ws.root.join(ALPHA), &mine).unwrap();
    assert_eq!(s.flush(ws, PATIENCE)["ok"], true);
    let now = std::fs::read_to_string(ws.root.join(ALPHA)).unwrap();
    assert!(!now.contains("<<<<"), "{now}");
    (mine, now)
}

fn last_audit(root: &Path) -> Value {
    serde_json::from_str(std::fs::read_to_string(root.join(".seogo/local/audit.jsonl")).unwrap().lines().last().unwrap()).unwrap()
}

#[test]
fn changes_of_different_lines_come_together() {
    let fx = common::fixture();
    let (ws, s) = open(fx.root(), true);
    let s = s.unwrap();
    let today = seogo::util::today(ws.config().unwrap().settings.utc_offset_hours);
    let (mine, now) = both_change(&ws, &s, |t| t.replace("last", "LAST").replace("2026-01-01", "2026-01-02"));
    assert_eq!(now, format!("---\ntitle: Alpha\nupdated: {today}\n---\n\n# Alpha\n\nFIRST\n\nmiddle\n\nLAST\n"));
    assert_eq!(wiki::page_get(&ws, "Alpha").unwrap()["text"], now);
    // the entry says what was in the file: a commit leaves the person's change to them
    let e = last_audit(fx.root());
    let file = &e["files"][0];
    assert_eq!((&e["merged"], &file["path"]), (&json!(true), &json!(ALPHA)));
    assert_eq!((&file["before"], &file["after"]), (&json!(seogo::txn::sha256(mine.as_bytes())), &json!(seogo::txn::sha256(now.as_bytes()))));
    // an editor that changes every line end
    let (_, now) = both_change(&ws, &s, |t| t.replace('\n', "\r\n"));
    assert!(now.contains("FIRST\r\n") && now.contains("last\r\n") && now.matches('\n').count() == now.matches("\r\n").count(), "{now:?}");
    assert!(saver::conflicts(fx.root()).is_empty());
}

#[test]
fn a_move_goes_on_when_a_linking_page_changed_elsewhere() {
    let fx = common::fixture();
    let (ws, s) = open(fx.root(), true);
    let c = common::hr();
    wiki::page_update(&ws, "Beta", "# Beta\n\nFirst line.\n\nSee [a](alpha.md).\n", &o(&c)).unwrap();
    wiki::page_move(&ws, "Alpha", &PageMove { dir: Some("plans"), ..Default::default() }, &o(&c)).unwrap();
    wiki::page_update_with(
        &ws,
        "Beta",
        &PageEdit { text: "First line.\n\nSee [a](plans/alpha.md).\n\nMore.\n", expect_sha: None, body_only: true, refresh_updated: true },
        &o(&c),
    )
    .unwrap();
    let s = s.unwrap();
    // beta.md is not what the first write started from, except in its heading
    fx.write("wiki/pages/beta.md", &format!("{}\nBy hand.\n", fx.read("wiki/pages/beta.md").replace("# Beta\n", "# Beta\n\nBy hand.\n")));
    let f = s.flush(&ws, PATIENCE);
    // its only text line was replaced: that is a conflict, and nothing of the move is there
    assert_eq!((&f["set_aside"], fx.root().join(ALPHA).exists(), fx.root().join("wiki/pages/plans").exists()), (&json!(3), true, false), "{f}");
    // on a page with more lines it is not
    fx.write("wiki/pages/beta.md", "# Beta\n\nFirst line.\n\nSee [a](alpha.md).\n\nLast line.\n");
    wiki::page_move(&ws, "Alpha", &PageMove { dir: Some("plans"), ..Default::default() }, &o(&c)).unwrap();
    fx.write("wiki/pages/beta.md", "# Beta\n\nBy hand.\n\nSee [a](alpha.md).\n\nLast line.\n");
    let f = s.flush(&ws, PATIENCE);
    assert_eq!((&f["ok"], &f["saved"], &f["set_aside"]), (&json!(true), &json!(1), &Value::Null), "{f}");
    assert_eq!(fx.read("wiki/pages/beta.md"), "# Beta\n\nBy hand.\n\nSee [a](plans/alpha.md).\n\nLast line.\n");
    assert!(!fx.root().join(ALPHA).exists() && fx.read("wiki/index.md").contains("pages/plans/alpha.md"));
}

fn settle(ws: &Workspace, op: Option<&str>, keep: Option<&str>, text: Option<&str>) -> Result<Value, String> {
    let c = common::hr();
    seogo::resolve::resolve(ws, op, keep, text, &o(&c))
}

/// The text that settles a conflict gets the line ends the file has by then.
#[test]
fn a_settled_page_keeps_its_line_ends() {
    let fx = common::fixture();
    with_crlf(&fx);
    let (ws, s) = open(fx.root(), true);
    let s = s.unwrap();
    for (keep, text, want) in [("seogo", None, "FIRST"), ("text", Some("# Alpha\n\nBoth.\n"), "Both.")] {
        both_change(&ws, &s, |t| t.replace("\r\n", "\n").replace("first", "erste").replace('\n', "\r\n"));
        let op = wiki::page_get(&ws, "Alpha").unwrap()["conflict"]["op"].as_str().unwrap().to_string();
        assert_eq!(settle(&ws, Some(&op), Some(keep), text).unwrap()["status"], "accepted");
        assert_eq!(s.flush(&ws, PATIENCE)["saved"], 1);
        let t = fx.read(ALPHA);
        assert!(t.contains(want) && t.matches("\r\n").count() == t.matches('\n').count(), "{t:?}");
    }
}

#[test]
fn a_write_that_was_kept_aside_is_settled_in_one_of_three_ways() {
    let fx = common::fixture();
    let (ws, s) = open(fx.root(), true);
    let s = s.unwrap();
    let conflict = || {
        let (mine, now) = both_change(&ws, &s, |t| t.replace("first", "erste"));
        assert_eq!(mine, now);
        let page = wiki::page_get(&ws, "Alpha").unwrap();
        assert_eq!((&page["text"], &page["conflict"]["actor"]), (&json!(mine), &json!("tester")));
        page["conflict"]["op"].as_str().unwrap().to_string()
    };
    assert_eq!(settle(&ws, None, None, None).unwrap()["count"], 0);

    let op = conflict();
    let list = settle(&ws, None, None, None).unwrap();
    assert_eq!((&list["count"], &list["conflicts"][0]["op"]), (&json!(1), &json!(op)), "{list}");
    let shown = settle(&ws, Some(&op), None, None).unwrap();
    let f = shown["files"].as_array().unwrap().iter().find(|f| f["path"] == ALPHA).unwrap();
    assert!(
        f["base"].as_str().unwrap().contains("first") && f["seogo"].as_str().unwrap().contains("FIRST") && f["person"].as_str().unwrap().contains("erste"),
        "{f}"
    );
    assert!(settle(&ws, Some(&op), Some("text"), None).is_err() && settle(&ws, Some("nope"), None, None).is_err());
    let v = settle(&ws, Some(&op), Some("person"), None).unwrap();
    assert_eq!((&v["ok"], &v["resolved"]), (&json!(true), &json!(op)));
    assert!(fx.read(ALPHA).contains("erste") && wiki::page_get(&ws, "Alpha").unwrap()["conflict"].is_null());
    assert!(settle(&ws, Some(&op), Some("person"), None).unwrap_err().contains("settled"));
    assert!(fx.root().join(".seogo/local/conflicts").join(&op).join("info.json").is_file(), "nothing is deleted");

    let op = conflict();
    let v = settle(&ws, Some(&op), Some("seogo"), None).unwrap();
    assert_eq!((&v["status"], &v["resolved"]), (&json!("accepted"), &json!(op)), "{v}");
    assert!(wiki::page_get(&ws, "Alpha").unwrap()["text"].as_str().unwrap().contains("FIRST"));
    assert_eq!(s.flush(&ws, PATIENCE)["saved"], 1);
    assert!(fx.read(ALPHA).contains("FIRST") && fx.read("wiki/log.md").contains(&op) && fx.read("wiki/index.md").contains("[Alpha](pages/alpha.md)"));
    assert_eq!(last_audit(fx.root())["tool"], "write_resolve");

    let op = conflict();
    fx.write(ALPHA, "# Alpha\n\nAgain by hand.\n");
    assert!(settle(&ws, Some(&op), Some("seogo"), None).unwrap_err().starts_with("conflict: "));
    settle(&ws, Some(&op), Some("person"), None).unwrap();

    let op = conflict();
    let both = "# Alpha\n\nerste FIRST\n";
    settle(&ws, Some(&op), Some("text"), Some(both)).unwrap();
    s.flush(&ws, PATIENCE);
    assert_eq!(fx.read(ALPHA), both);
    assert!(saver::conflicts(fx.root()).is_empty());
}

#[test]
fn a_page_somebody_deleted_or_made_first_is_theirs() {
    let fx = common::fixture();
    let (ws, s) = open(fx.root(), true);
    let c = common::hr();
    wiki::page_update(&ws, "Beta", "# Beta\n\nNew.\n", &o(&c)).unwrap();
    wiki::page_create(&ws, "Delta Plan", "Ours.", None, &o(&c)).unwrap();
    std::fs::remove_file(fx.root().join("wiki/pages/beta.md")).unwrap();
    fx.write("wiki/pages/delta-plan.md", "# Theirs\n");
    let s = s.unwrap();
    assert_eq!(s.flush(&ws, PATIENCE)["set_aside"], 2);
    assert!(!fx.root().join("wiki/pages/beta.md").exists());
    assert_eq!(fx.read("wiki/pages/delta-plan.md"), "# Theirs\n");
    // a page can come back this way
    let list = settle(&ws, None, None, None).unwrap();
    let op = list["conflicts"].as_array().unwrap().iter().find(|c| c["tool"] == "wiki_page_update").unwrap()["op"].as_str().unwrap().to_string();
    settle(&ws, Some(&op), Some("seogo"), None).unwrap();
    s.flush(&ws, PATIENCE);
    assert_eq!(fx.read("wiki/pages/beta.md"), "# Beta\n\nNew.\n");
}

/// The index is a page somebody may have written: before seogo came, or while a
/// write waits. Saving does not replace it either.
#[test]
fn an_index_that_a_person_wrote_stays_when_writes_are_saved() {
    for before in [true, false] {
        let fx = common::fixture();
        let mine = "# Welcome\n\nRead [Alpha](pages/alpha.md) first.\n";
        if before {
            fx.write("wiki/index.md", mine);
        }
        let (ws, s) = open(fx.root(), true);
        let s = s.unwrap();
        let c = common::hr();
        let page = |title: &str| wiki::page_create(&ws, title, "Text.", None, &o(&c)).unwrap();
        let told = |r: &Value| r["notice"].as_str().is_some_and(|n| n.contains("wiki/index.md was not made by seogo"));
        let r = page("Zeta");
        assert!(r["status"] == "accepted" && told(&r) == before, "{before} {r}");
        if !before {
            ws.snapshot().unwrap();
            assert!(ws.read_file("wiki/index.md").unwrap().is_some_and(|t| String::from_utf8(t).unwrap().contains("zeta.md")));
            fx.write("wiki/index.md", mine);
        }
        let f = s.flush(&ws, PATIENCE);
        assert_eq!((&f["ok"], &f["saved"], &f["conflicts"]), (&json!(true), &json!(1), &json!(0)), "{f}");
        assert!(fx.read("wiki/index.md") == mine && fx.read("wiki/pages/zeta.md").contains("Text."), "{before}");
        assert_eq!(ws.read_file("wiki/index.md").unwrap().unwrap(), mine.as_bytes(), "{before}");

        // its links follow a page that moves, as in any other page
        let v = wiki::page_move(&ws, "Alpha", &PageMove { slug: Some("first"), ..Default::default() }, &o(&c)).unwrap();
        assert!(told(&v), "{v}");
        assert_eq!(s.flush(&ws, PATIENCE)["conflicts"], 0);
        assert_eq!(fx.read("wiki/index.md"), mine.replace("alpha.md", "first.md"), "{before}");
        // without the file seogo makes it again
        std::fs::remove_file(fx.root().join("wiki/index.md")).unwrap();
        ws.invalidate();
        assert!(!told(&page("Eta")));
        s.flush(&ws, PATIENCE);
        assert!(fx.read("wiki/index.md").contains("(pages/eta.md)") && fx.read("wiki/index.md").contains("(pages/zeta.md)"));
    }
}

/// Everybody who should know of a conflict is told.
#[test]
fn a_conflict_is_told() {
    let fx = early();
    let told = fx.dir.path().join("told.txt");
    let (file, text) = local(&fx);
    std::fs::write(&file, format!("{text}\n[hooks]\non_conflict = {}\n", touch(&told))).unwrap();
    let (_s, _) = serve(&fx);
    let bundle = || call(&fx, "context_bundle", &json!({"name": "room", "id": "Dev"}), &[]).1.to_string();
    assert!(!bundle().contains("write_resolve"));
    call(&fx, "wiki_page_update", &hr(&fx, json!({"id": "Gamma", "text": "# Gamma\n\nOurs.\n"})), &[]);
    fx.write("wiki/pages/gamma.md", "# Gamma\n\nTheirs.\n");
    call(&fx, "workspace_flush", &json!({}), &[]);
    wait_for(&told);
    let text = bundle();
    assert!(text.contains("wiki/pages/gamma.md. `write_resolve`"), "{text}");
    let (_, v, _) = call(&fx, "write_resolve", &hr(&fx, json!({})), &[]);
    assert_eq!(v["count"], 1, "{v}");
    let (code, v, _) = call(&fx, "write_resolve", &hr(&fx, json!({"op": v["conflicts"][0]["op"], "keep": "person"})), &[]);
    assert_eq!((code, &v["ok"]), (0, &json!(true)), "{v}");
    assert!(!bundle().contains("write_resolve"));
}

/// As in a server: changes are watched, and looked at after `quiet` ms.
fn watching(fx: &common::Fx, quiet: u64, full_check: Duration, watch: bool) -> (Arc<Workspace>, Arc<Saver>) {
    let ws = Arc::new(Workspace::open(fx.root(), None).unwrap());
    let ms = Duration::from_millis;
    let idle = seogo::idle::Settings { quiet: ms(quiet), max_delay: ms(20 * quiet), full_check, watch };
    assert!(ws.set_scheduler(seogo::idle::Scheduler::new(idle)));
    let s = Saver::start(&ws, Settings { quiet: LONG, max_delay: LONG, dir: None }, true).unwrap();
    seogo::watch::start(&ws, None);
    (ws, s)
}

fn soon(what: &str, mut f: impl FnMut() -> bool) {
    let end = std::time::Instant::now() + Duration::from_secs(20);
    while !f() {
        assert!(std::time::Instant::now() < end, "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

const LINES: &str = "# Gamma\n\nfirst\n\nmiddle\n\nlast\n";
const GAMMA: &str = "wiki/pages/gamma.md";

fn waits(ws: &Workspace, s: &Saver) -> Value {
    s.status(&ws.root)["waiting"].clone()
}

#[test]
fn a_page_somebody_changes_is_put_together_soon() {
    // reported; missed, and found by the check of everything; found by a call
    for how in ["watch", "missed", "no watch"] {
        let fx = common::fixture();
        fx.write(GAMMA, LINES);
        let full = if how == "missed" { Duration::from_secs(1) } else { LONG };
        let (ws, s) = watching(&fx, 200, full, how != "no watch");
        let c = common::hr();
        wiki::page_update(&ws, "Beta", "# Beta\n\nWaits on.\n", &o(&c)).unwrap();
        wiki::page_update(&ws, "Gamma", &LINES.replace("first", "FIRST"), &o(&c)).unwrap();
        let busy = (how == "missed").then(|| ws.scheduler().call_guard());
        fx.write(GAMMA, &LINES.replace("last", "LAST"));
        if busy.is_some() {
            soon("the change is seen", || ws.watcher().unwrap().pending() > 0);
            ws.watcher().unwrap().forget_pending();
        }
        drop(busy);
        let both = LINES.replace("first", "FIRST").replace("last", "LAST");
        soon(how, || wiki::page_get(&ws, "Gamma").unwrap()["text"] == both);
        assert_eq!(fx.read(GAMMA), both);
        // what nobody touched has time
        soon("the note", || waits(&ws, &s) == 1);
        assert!(!fx.read("wiki/pages/beta.md").contains("Waits on.") && !fx.read("wiki/index.md").contains("Waits on."));
        assert!(saver::conflicts(fx.root()).is_empty());
        assert_eq!(s.flush(&ws, PATIENCE)["saved"], 1);
    }
}

#[test]
fn seogos_own_writes_do_not_hurry_and_an_editor_is_waited_for() {
    let fx = common::fixture();
    fx.write(GAMMA, LINES);
    let (ws, s) = watching(&fx, 600, LONG, true);
    let c = common::hr();
    // saved, and written again at once: the watcher tells of the first
    for text in ["one", "two", "three"] {
        wiki::page_update(&ws, "Gamma", &LINES.replace("first", text), &o(&c)).unwrap();
        if text != "three" {
            s.flush(&ws, PATIENCE);
        }
    }
    std::thread::sleep(Duration::from_millis(3500));
    assert_eq!((waits(&ws, &s), ws.watcher().unwrap().pending()), (json!(1), 0));
    assert!(fx.read(GAMMA).contains("two"));
    let audit = || fx.read(".seogo/local/audit.jsonl").lines().count();
    let before = audit();
    for n in 0..12 {
        fx.write(GAMMA, &LINES.replace("first", "two").replace("last", &format!("save {n}")));
        std::thread::sleep(Duration::from_millis(250));
        assert_eq!(audit(), before, "after {n}");
    }
    soon("saved once they stop", || waits(&ws, &s) == 0);
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!((audit(), fx.read(GAMMA)), (before + 1, LINES.replace("first", "three").replace("last", "save 11")));
}

#[test]
fn a_change_of_the_same_lines_is_told_soon() {
    let fx = early();
    let told = fx.dir.path().join("told.txt");
    let (file, text) = local(&fx);
    std::fs::write(&file, format!("{text}\n[idle]\nquiet_ms = 200\n\n[hooks]\non_conflict = {}\n", touch(&told))).unwrap();
    let (_s, _) = serve(&fx);
    call(&fx, "wiki_page_update", &hr(&fx, json!({"id": "Gamma", "text": "# Gamma\n\nOurs.\n"})), &[]);
    fx.write(GAMMA, "# Gamma\n\nTheirs.\n");
    wait_for(&told);
    let bundle = call(&fx, "context_bundle", &json!({"name": "room", "id": "Dev"}), &[]).1.to_string();
    assert!(bundle.contains("wiki/pages/gamma.md. `write_resolve`"), "{bundle}");
    assert!(fx.read(GAMMA).contains("Theirs."));
    // a memory entry
    let (_, a, _) = call(&fx, "memory_add", &hr(&fx, json!({"id": "0001", "text": "Tea at four."})), &[]);
    call(&fx, "workspace_flush", &json!({}), &[]);
    call(&fx, "memory_update", &hr(&fx, json!({"id": a["item"]["id"], "text": "Tea at five."})), &[]);
    let dir = fx.root().join("memories/0001");
    let entry = std::fs::read_dir(dir).unwrap().next().unwrap().unwrap().path();
    std::fs::write(&entry, std::fs::read_to_string(&entry).unwrap().replace("at four", "at noon")).unwrap();
    soon("the entry is kept aside", || saver::conflicts(fx.root()).len() == 2);
    soon("theirs is read", || call(&fx, "memory_list", &json!({"id": "0001"}), &[]).1.to_string().contains("Tea at noon."));
}

#[test]
fn a_page_another_process_wrote_is_in_the_index() {
    let fx = common::fixture();
    let (ws, s) = open(fx.root(), true);
    let c = common::hr();
    wiki::page_create(&ws, "Delta Plan", "x", None, &o(&c)).unwrap();
    // a command on this PC does not know of the server's snapshot
    let entry = json!({"time": "2026-01-05T00:00:00Z", "txn": "t", "tool": "x", "files": [{"path": "wiki/pages/omega.md"}]});
    fx.write("wiki/pages/omega.md", "# Omega\n");
    fx.write(".seogo/local/audit.jsonl", &format!("{entry}\n"));
    assert_eq!(s.unwrap().flush(&ws, PATIENCE)["saved"], 1);
    let index = fx.read("wiki/index.md");
    assert!(index.contains("[Omega](pages/omega.md)") && index.contains("[Delta Plan](pages/delta-plan.md)"), "{index}");
}

#[test]
fn writes_at_the_same_time_are_all_in_the_index_and_the_log() {
    let fx = common::fixture();
    let (ws, s) = open(fx.root(), true);
    std::thread::scope(|t| {
        for a in 0..4 {
            let ws = &ws;
            t.spawn(move || {
                let c = common::hr();
                for b in 0..4 {
                    wiki::page_create(ws, &format!("Page {a} {b}"), &format!("To [the one before](page-{a}-{}.md).", b + 9), None, &o(&c)).unwrap();
                }
            });
        }
        let (ws, s) = (&ws, s.as_ref().unwrap());
        // a move depends on every other page
        t.spawn(move || {
            let c = common::hr();
            for dir in ["one", "two", "one", "two"] {
                wiki::page_move(ws, "Gamma", &PageMove { dir: Some(dir), ..Default::default() }, &o(&c)).unwrap();
            }
        });
        let saving = t.spawn(move || {
            for _ in 0..5 {
                assert_eq!(s.flush(ws, PATIENCE)["ok"], true);
            }
        });
        // while the lines go from the layer into the file they are there once
        let mut had = 0;
        while !saving.is_finished() {
            let log = String::from_utf8(ws.read_file("wiki/log.md").unwrap().unwrap_or_default()).unwrap();
            let mut made: Vec<&str> = log.lines().filter(|l| l.contains(" create [")).collect();
            assert!(made.len() >= had, "a line is gone: {log}");
            had = made.len();
            made.sort();
            made.dedup();
            assert_eq!(made.len(), had, "a line is there twice: {log}");
            std::thread::sleep(Duration::from_millis(1));
        }
    });
    let shown = wiki::page_get(&ws, "wiki/index").unwrap()["text"].clone();
    assert_eq!(s.unwrap().flush(&ws, PATIENCE)["ok"], true);
    let (index, log) = (fx.read("wiki/index.md"), fx.read("wiki/log.md"));
    assert_eq!(shown, index);
    assert_eq!((index.matches("[Page ").count(), log.matches("create [Page ").count(), log.matches("# Log").count()), (16, 16, 1), "{index}{log}");
    assert!(index.contains("(pages/two/gamma.md)") && log.matches("move [Gamma](pages/two/gamma.md)").count() == 4, "{index}{log}");
    assert!(saver::conflicts(fx.root()).is_empty());
}

#[test]
fn a_write_that_cannot_wait_comes_after_those_that_do() {
    let fx = common::fixture();
    let (ws, s) = open(fx.root(), true);
    let c = common::hr();
    wiki::page_update(&ws, "Beta", "# Beta\n\nOne.\n", &o(&c)).unwrap();
    s.unwrap().close();
    let v = wiki::page_update(&ws, "Beta", "# Beta\n\nTwo.\n", &o(&c)).unwrap();
    assert!(v["op"].is_null(), "{v}");
    assert_eq!(fx.read("wiki/pages/beta.md"), "# Beta\n\nTwo.\n");
    assert_eq!(fx.read("wiki/log.md").matches("update [Beta]").count(), 2);
    assert!(saver::conflicts(fx.root()).is_empty());
}

/// A hook looks at the files: it comes when they are there.
#[test]
fn a_hook_runs_when_the_page_is_in_its_file() {
    let fx = early();
    let told = fx.dir.path().join("told.txt");
    let (file, text) = local(&fx);
    std::fs::write(&file, format!("{text}\n[hooks]\non_change = {}\n", touch(&told))).unwrap();
    let (_s, _) = serve(&fx);
    let (code, v, err) = call(&fx, "wiki_page_create", &page(&fx, "Delta Plan"), &[]);
    assert_eq!((code, &v["status"]), (0, &json!("accepted")), "{v} {err}");
    std::thread::sleep(Duration::from_millis(500));
    assert!(!told.exists(), "before it is saved");
    call(&fx, "workspace_flush", &json!({}), &[]);
    wait_for(&told);
}

/// A hook that makes this file.
fn touch(file: &Path) -> Value {
    let f = file.to_string_lossy();
    if cfg!(windows) { json!(["cmd", "/c", format!("echo hook>>{}", f.replace('/', "\\"))]) } else { json!(["sh", "-c", format!("echo hook >> '{f}'")]) }
}

fn wait_for(file: &Path) {
    let end = std::time::Instant::now() + Duration::from_secs(20);
    while !file.exists() {
        assert!(std::time::Instant::now() < end, "the hook did not run");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The per-PC settings of the fixture's workspace.
fn local(fx: &common::Fx) -> (PathBuf, String) {
    let name = seogo::local::path(fx.root()).file_name().unwrap().to_owned();
    let file = fx.dir.path().join("config").join("workspaces").join(name);
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    (file, text)
}

/// The fixture on a PC whose server answers early.
fn early() -> common::Fx {
    let fx = common::fixture();
    let (file, _) = local(&fx);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "[accept]\nmode = \"async\"\n").unwrap();
    fx
}

/// A page is moved, and moved again while the first move is kept aside; or
/// somebody deletes it before the move is saved. It is not made again elsewhere.
#[test]
fn a_page_that_is_not_there_is_not_moved() {
    let c = common::hr();
    let into = |dir: &'static str| PageMove { dir: Some(dir), ..Default::default() };
    for deleted in [false, true] {
        let fx = common::fixture();
        let (ws, s) = open(fx.root(), true);
        let s = s.unwrap();
        wiki::page_move(&ws, "Gamma", &into("one"), &o(&c)).unwrap();
        if deleted {
            std::fs::remove_file(fx.root().join(GAMMA)).unwrap();
        } else {
            fx.write(GAMMA, &(fx.read(GAMMA) + "\nby hand\n"));
            let (ws2, s2) = (ws.clone(), s.clone());
            // when the next move has read everything and is about to be answered
            fault::on("planned_later", move || assert_eq!(s2.flush(&ws2, PATIENCE)["set_aside"], 1));
            wiki::page_move(&ws, "Gamma", &into("two"), &o(&c)).unwrap();
        }
        let f = s.flush(&ws, PATIENCE);
        assert_eq!((&f["ok"], &f["set_aside"]), (&json!(true), &json!(1)), "{f}");
        let pages: Vec<_> = files(fx.root()).into_iter().filter(|(p, t)| p.starts_with("wiki/pages/") && t.contains("# Gamma")).map(|(p, _)| p).collect();
        assert_eq!(pages, if deleted { vec![] } else { vec![GAMMA.to_string()] });
        assert!(!fx.root().join("wiki/log.md").exists() || !fx.read("wiki/log.md").contains("move [Gamma]"));
    }
}

/// A write is made from what the ones before it left, though the files do not have
/// it yet: what it reads once is the answered text, not the file.
#[test]
fn a_write_starts_from_answered_ones_that_are_not_saved() {
    let c = common::hr();
    let fx = common::fixture();
    let (ws, s) = open(fx.root(), true);
    let s = s.unwrap();
    let old = fx.read(GAMMA);
    wiki::page_update(&ws, "Gamma", "# Gamma\n\nfirst\n", &o(&c)).unwrap();
    // the heading comes from the page as it is
    wiki::page_update(&ws, "Gamma", "# Gamma Two\n\nsecond\n", &o(&c)).unwrap();
    wiki::page_update_with(&ws, "Gamma", &PageEdit { body_only: true, ..PageEdit::new("third\n") }, &o(&c)).unwrap();
    wiki::page_move(&ws, "Gamma", &PageMove { dir: Some("later"), ..Default::default() }, &o(&c)).unwrap();
    assert_eq!((fx.read(GAMMA), fx.root().join("wiki/log.md").exists()), (old, false));
    let f = s.flush(&ws, PATIENCE);
    assert_eq!((&f["ok"], &f["saved"], &f["set_aside"]), (&json!(true), &json!(4), &Value::Null), "{f}");
    assert!(!fx.root().join(GAMMA).exists());
    assert_eq!(fx.read("wiki/pages/later/gamma.md"), "# Gamma Two\n\nthird\n");
    let log = fx.read("wiki/log.md");
    let verbs: Vec<_> = log.lines().filter(|l| l.starts_with("- ")).map(|l| l.split(' ').nth(3).unwrap()).collect();
    assert_eq!(verbs, ["update", "update", "update", "move"], "{log}");
}

/// Do `f` when a write planned on this thread has read its file number `n` (from 0).
fn after_read(n: usize, f: Box<dyn FnOnce()>) {
    fault::on("read_once", move || if n == 0 { f() } else { after_read(n - 1, f) });
}

/// Something is saved or kept aside while a write is planned, after any of its
/// reads: the plan says what it was made from, so nothing is made twice and no
/// line of the log becomes another one.
#[test]
fn what_is_saved_while_a_write_is_planned_does_not_mix_with_it() {
    // each on its own thread: a step that is not reached is left there
    for moves in [false, true] {
        let steps = std::thread::spawn(move || (0..12).take_while(|n| saved_while_planned(moves, *n)).count()).join().unwrap();
        assert!((3..12).contains(&steps), "{steps}");
    }
}

/// False: the write reads fewer files.
fn saved_while_planned(moves: bool, n: usize) -> bool {
    let c = common::hr();
    let into = |dir: &'static str| PageMove { dir: Some(dir), ..Default::default() };
    let fx = common::fixture();
    let (ws, s) = open(fx.root(), true);
    let s = s.unwrap();
    let text = |p: &str| wiki::page_get(&ws, p).unwrap()["text"].as_str().unwrap().to_string();
    wiki::page_update(&ws, "Beta", &(text("Beta") + "\none\n"), &o(&c)).unwrap();
    // this one is kept aside, and so is what the next write starts from
    wiki::page_move(&ws, "Gamma", &into("away"), &o(&c)).unwrap();
    wiki::page_update(&ws, "Alpha", &(text("Alpha") + "\ntwo\n"), &o(&c)).unwrap();
    let gamma = text("Gamma");
    let done = std::rc::Rc::new(std::cell::Cell::new(false));
    let (ws2, s2, path, flag) = (ws.clone(), s.clone(), fx.root().join(GAMMA), done.clone());
    let by_hand = std::fs::read_to_string(&path).unwrap() + "\nby hand\n";
    let theirs = by_hand.clone();
    after_read(
        n,
        Box::new(move || {
            std::fs::write(path, theirs).unwrap();
            assert_eq!(s2.flush(&ws2, PATIENCE)["set_aside"], 1);
            flag.set(true);
        }),
    );
    let r = match moves {
        true => wiki::page_move(&ws, "Beta", &into("later"), &o(&c)),
        false => wiki::page_update(&ws, "Gamma", &(gamma + "\nthree\n"), &o(&c)),
    };
    if !done.get() {
        return false;
    }
    s.flush(&ws, PATIENCE);
    let all = files(fx.root());
    let with = |t: &str| all.iter().filter(|(p, x)| p.starts_with("wiki/pages/") && x.contains(t)).map(|(p, _)| p.as_str()).collect::<Vec<_>>();
    assert_eq!((with("# Gamma"), fx.read(GAMMA)), (vec![GAMMA], by_hand), "after read {n}: {r:?}");
    let log = fx.read("wiki/log.md");
    let lines = |t: &str| log.lines().filter(|l| l.contains(t)).count();
    let moved = usize::from(moves && r.is_ok());
    assert_eq!([lines("update [Beta]"), lines("update [Alpha]"), lines("move [Gamma]"), lines("move [Beta]")], [1, 1, 0, moved], "after read {n}: {log}");
    true
}

// ---------------------------------------------------------------- killed

const ROOT: &str = "SEOGO_TEST_WIKI_ROOT";
const POINT: &str = "SEOGO_TEST_WIKI_POINT";

/// The process that is killed. Prints a line for each answer.
#[test]
fn killed_child() {
    let (Ok(root), Ok(point)) = (std::env::var(ROOT), std::env::var(POINT)) else { return };
    let root = PathBuf::from(root);
    seogo::local::isolate_state(root.parent().unwrap().join("state"));
    let (ws, s) = open(&root, true);
    // the point is reached first by a move, and then by the rounds of saving
    let (point, at) = point.split_once('@').unwrap();
    for n in 1..=STEPS {
        if at == n.to_string() {
            fault::die_at(point);
        }
        step(&ws, n).unwrap();
        println!("answered {n}");
    }
    if point == "answered" {
        seogo::txn::fault::end_now();
    }
    fault::die_at(point);
    s.unwrap().flush(&ws, PATIENCE);
    // the last points are after the last answer
    std::thread::sleep(Duration::from_secs(20));
}

#[test]
fn a_kill_at_any_point_leaves_the_wiki_of_the_answered_writes() {
    let points = [
        "log_half@3",
        "log_synced@3",
        "accepted@8",
        "answered@0",
        "save_begin@0",
        "txn_staging@0",
        "txn_audited@0",
        "txn_renaming@0",
        "txn_committed@0",
        "save_files@0",
        "save_answers@0",
        "save_noted@0",
    ];
    // what the wiki is after so many writes
    let fx = common::fixture();
    let (ws, _) = open(fx.root(), false);
    let mut want = vec![files(fx.root())];
    for n in 1..=STEPS {
        step(&ws, n).unwrap();
        want.push(files(fx.root()));
    }
    for some in points.chunks(4) {
        std::thread::scope(|t| {
            for p in some {
                let want = &want;
                t.spawn(move || killed_at(p, want));
            }
        });
    }
}

fn killed_at(point: &str, want: &[BTreeMap<String, String>]) {
    let fx = common::fixture();
    let child = |test: &str| {
        let mut c = std::process::Command::new(std::env::current_exe().unwrap());
        c.args(["--exact", test, "--nocapture", "--test-threads=1"]).env(ROOT, fx.root()).env(POINT, point);
        c.output().unwrap()
    };
    let out = child("killed_child");
    let said = String::from_utf8_lossy(&out.stdout).to_string();
    let bad = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(!out.status.success() && !said.contains("panicked") && !bad.contains("panicked"), "{point}: {said}{bad}");
    let answered = (1..=STEPS).filter(|n| said.contains(&format!("answered {n}\n")) || said.contains(&format!("answered {n}\r"))).count();
    let out = child("after_the_kill");
    let after = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(out.status.success(), "{point}: {after}{}", String::from_utf8_lossy(&out.stderr));
    let count: usize = after.lines().find_map(|l| l.strip_prefix("wiki ")).unwrap().trim().parse().unwrap();
    assert!(count == answered || (count == answered + 1 && !point.starts_with("log_half")), "{point}: {count} of {answered}");
    assert_eq!(files(fx.root()), want[count], "{point}");
}

/// The process after the killed one: it saves what it finds, twice.
#[test]
fn after_the_kill() {
    let (Ok(root), Ok(_)) = (std::env::var(ROOT), std::env::var(POINT)) else { return };
    let root = PathBuf::from(root);
    seogo::local::isolate_state(root.parent().unwrap().join("state"));
    let (ws, s) = open(&root, true);
    let s = s.unwrap();
    let seen = wiki::page_list(&ws, None).unwrap();
    let lines = || -> Vec<String> { wiki::page_get(&ws, "wiki/log").unwrap()["text"].as_str().unwrap().lines().map(String::from).collect() };
    let mut log = lines();
    // killed between the files and the note that they are there: until the first
    // round has asked the audit log, the lines show twice
    let half = log.len() / 2;
    if log[..half] == log[half..] {
        log.truncate(half);
    }
    for _ in 0..2 {
        assert_eq!(s.flush(&ws, PATIENCE)["ok"], true);
        assert_eq!((&wiki::page_list(&ws, None).unwrap(), &lines()), (&seen, &log));
    }
    assert!(saver::conflicts(&root).is_empty() && seogo::txn::leftovers(&root).is_empty());
    s.stop(&ws, PATIENCE);
    // a line for each write; a move is one more
    println!("\nwiki {}", log.iter().filter(|l| l.starts_with("- ")).count());
}

/// The process that is killed while it keeps a write aside, or while it settles
/// that.
#[test]
fn killed_in_a_conflict() {
    let (Ok(root), Ok(point)) = (std::env::var(ROOT), std::env::var(POINT)) else { return };
    let root = PathBuf::from(root);
    seogo::local::isolate_state(root.parent().unwrap().join("state"));
    let (ws, s) = open(&root, true);
    let s = s.unwrap();
    let (point, at) = point.split_once('@').unwrap();
    let c = common::hr();
    wiki::page_update(&ws, "Beta", "# Beta\n\nOurs.\n", &o(&c)).unwrap();
    std::fs::write(root.join("wiki/pages/beta.md"), "# Beta\n\nTheirs.\n").unwrap();
    println!("\nanswered 1");
    if at == "aside" {
        fault::die_at(point);
    }
    s.flush(&ws, PATIENCE);
    // the round is over a moment after what it saved
    std::thread::sleep(Duration::from_millis(if at == "aside" { 20_000 } else { 300 }));
    let list = settle(&ws, None, None, None).unwrap();
    if at == "answer" {
        fault::die_at(point);
    }
    settle(&ws, list["conflicts"][0]["op"].as_str(), Some("seogo"), None).unwrap();
    println!("answered 2");
    fault::die_at(point);
    s.flush(&ws, PATIENCE);
    std::thread::sleep(Duration::from_secs(20));
}

#[test]
fn a_kill_in_a_conflict_loses_no_text() {
    let aside = ["save_begin", "save_files", "save_answers", "save_noted"].map(|p| (p, "aside"));
    let answer = ["log_half", "log_synced", "accepted", "resolve_mark"].map(|p| (p, "answer"));
    let save = ["save_begin", "txn_audited", "txn_renaming", "txn_committed", "save_files", "save_answers", "save_noted"].map(|p| (p, "save"));
    let all: Vec<(&str, &str)> = aside.into_iter().chain(answer).chain(save).collect();
    for some in all.chunks(5) {
        std::thread::scope(|t| {
            for (point, at) in some {
                t.spawn(move || {
                    let fx = common::fixture();
                    let child = |test: &str| {
                        let mut c = std::process::Command::new(std::env::current_exe().unwrap());
                        c.args(["--exact", test, "--nocapture", "--test-threads=1"]).env(ROOT, fx.root()).env(POINT, format!("{point}@{at}"));
                        let o = c.output().unwrap();
                        (o.status.success(), String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr))
                    };
                    let (whole, said) = child("killed_in_a_conflict");
                    assert!(!whole && !said.contains("panicked") && said.contains("answered 1"), "{point}@{at}: {said}");
                    assert_eq!(said.contains("answered 2"), *at == "save", "{point}@{at}: {said}");
                    let (whole, said) = child("after_the_conflict");
                    assert!(whole && said.contains("all is well"), "{point}@{at}: {said}");
                });
            }
        });
    }
}

#[test]
fn after_the_conflict() {
    let (Ok(root), Ok(point)) = (std::env::var(ROOT), std::env::var(POINT)) else { return };
    let root = PathBuf::from(root);
    seogo::local::isolate_state(root.parent().unwrap().join("state"));
    let (ws, s) = open(&root, true);
    let s = s.unwrap();
    let page = || std::fs::read_to_string(root.join("wiki/pages/beta.md")).unwrap();
    let (theirs, ours) = ("# Beta\n\nTheirs.\n", "# Beta\n\nOurs.\n");
    assert_eq!(s.flush(&ws, PATIENCE)["ok"], true);
    let left = saver::conflicts(&root);
    if point.ends_with("@aside") || point.starts_with("log_half") {
        // the file is the person's, and the other text is in one folder
        assert_eq!((page().as_str(), left.len()), (theirs, 1));
    } else {
        assert_eq!(page(), ours);
        // marked as settled, unless it was killed before that
        assert_eq!(left.len(), usize::from(point.ends_with("@answer")), "{point}");
    }
    // whoever got no answer asks again
    if let Some(op) = settle(&ws, None, None, None).unwrap()["conflicts"][0]["op"].as_str() {
        settle(&ws, Some(op), Some("seogo"), None).unwrap();
        assert_eq!(s.flush(&ws, PATIENCE)["ok"], true);
    }
    assert_eq!((page().as_str(), saver::conflicts(&root).len()), (ours, 0));
    let log = std::fs::read_to_string(root.join("wiki/log.md")).unwrap();
    assert_eq!((log.matches(" resolve [Beta]").count(), log.matches(" update [Beta]").count()), (1, 0), "{log}");
    assert!(seogo::txn::leftovers(&root).is_empty());
    println!("\nall is well");
}

/// Saving later holds a file like any write does, from the comparison until it
/// is replaced: a person who saves just then is told that it is in use.
#[cfg(windows)]
#[test]
fn nobody_can_save_while_a_file_is_replaced_later() {
    fn at_each_swap(root: PathBuf, tell: std::sync::mpsc::Sender<String>) {
        fault::on("txn_swap", move || {
            let to_write = |p: &str| std::fs::OpenOptions::new().append(true).open(root.join(p));
            files(&root).into_keys().filter(|p| to_write(p).is_err_and(|e| e.raw_os_error() == Some(32))).for_each(|p| tell.send(p).unwrap());
            at_each_swap(root, tell);
        });
    }
    let c = common::hr();
    let fx = common::fixture();
    let (ws, s) = open(fx.root(), true);
    let s = s.unwrap();
    let edit = |id: &str, text: &str| wiki::page_update(&ws, id, text, &o(&c)).unwrap();
    let first = edit("Beta", "# Beta\n\nOne.\n");
    let (tell, held) = std::sync::mpsc::channel();
    let root = fx.root().to_path_buf();
    // this runs on the thread that saves, so the next round is watched
    s.when_saved(first["op"].as_str().unwrap(), move || at_each_swap(root, tell));
    assert_eq!(s.flush(&ws, PATIENCE)["saved"], 1);
    let before = files(fx.root());
    edit("Gamma", "# Gamma\n\nTwo.\n");
    assert_eq!(s.flush(&ws, PATIENCE)["saved"], 1);
    let changed: Vec<_> = files(fx.root()).into_iter().filter(|(p, t)| before.get(p) != Some(t)).map(|(p, _)| p).collect();
    let mut held: Vec<_> = held.try_iter().collect();
    held.sort();
    assert!(changed.contains(&GAMMA.to_string()), "{changed:?}");
    assert_eq!(held, changed);
}
