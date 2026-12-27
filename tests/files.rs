//! Workspace files by path: `file_find` and `file_read`.
mod common;
use seogo::accept_log::{Accept, FileOp};
use seogo::files::{self, FileReadReq};
use seogo::saver::{PATIENCE, Saver, Settings};
use seogo::store::Workspace;
use seogo::wiki::{self, PageMove, WriteOpts};
use serde_json::{Value, json};

const GUIDE: &str = include_str!("fixtures/files/guide.md");

fn opened(files: &str) -> common::Fx {
    let fx = common::fixture();
    // never as long as before: a file that changes twice in one tick of the clock and
    // keeps its length looks like the same file
    let cfg = fx.read("seogo.toml").replace("[files]\nroots = [\"docs\"]", &format!("# {}\n[files]\n{files}", "-".repeat(80)));
    fx.write("seogo.toml", &cfg);
    fx.write("docs/guide.md", GUIDE);
    fx
}

fn docs() -> common::Fx {
    opened("roots = [\"docs\"]")
}

fn read(fx: &common::Fx, args: Value) -> Result<Value, Value> {
    let r: FileReadReq = serde_json::from_value(args).unwrap();
    files::read(&fx.ws, &r, 40_000).map_err(|e| serde_json::from_str::<Value>(&e.to_string()).unwrap()["error"].clone())
}

fn text(fx: &common::Fx, args: Value) -> String {
    read(fx, args).unwrap()["files"][0]["text"].as_str().unwrap().to_string()
}

fn code(fx: &common::Fx, path: &str) -> String {
    read(fx, json!({"paths": [path]})).expect_err(path)["code"].as_str().unwrap().to_string()
}

fn guide() -> String {
    GUIDE.replace("\r\n", "\n")
}

#[test]
fn a_file_its_lines_and_its_sections() {
    let (fx, all) = (docs(), guide());
    let v = read(&fx, json!({"paths": ["docs/guide.md"]})).unwrap();
    assert_eq!(v["files"][0]["text"], all);
    assert_eq!((&v["files"][0]["lines"], &v["files"][0]["first_line"]), (&json!(all.lines().count()), &json!(1)));
    assert!(v.get("next").is_none() && v.get("truncated").is_none(), "{v}");
    // every range of lines is what the file has there
    let lines: Vec<&str> = all.split_inclusive('\n').collect();
    for from in 1..=lines.len() {
        for to in from..=lines.len() + 1 {
            assert_eq!(text(&fx, json!({"paths": ["docs/guide.md"], "lines": format!("{from}-{to}")})), lines[from - 1..to.min(lines.len())].concat());
        }
        assert_eq!(text(&fx, json!({"paths": ["docs/guide.md"], "lines": format!("{from}-")})), lines[from - 1..].concat());
    }
    for bad in ["0", "5-3", "x", "", "-", "999"] {
        assert_eq!(read(&fx, json!({"paths": ["docs/guide.md"], "lines": bad})).unwrap_err()["code"], "invalid_argument", "{bad:?}");
    }
    // the headings: not those in the front matter and in the code block
    let v = read(&fx, json!({"paths": ["docs/guide.md"], "toc": true})).unwrap();
    let toc = v["files"][0]["toc"].as_array().unwrap().clone();
    assert_eq!(toc.iter().map(|h| h["level"].as_u64().unwrap()).collect::<Vec<_>>(), [1, 2, 3, 3, 2, 1]);
    assert!(v["files"][0].get("text").is_none());
    for h in &toc {
        // by its heading (a full heading wins over a part of another one)
        let one = read(&fx, json!({"paths": ["docs/guide.md"], "section": h["heading"]})).unwrap();
        let (got, line) = (one["files"][0]["text"].as_str().unwrap(), h["line"].as_u64().unwrap() as usize);
        assert_eq!(one["files"][0]["first_line"], h["line"]);
        assert_eq!(got.len() as u64, h["bytes"].as_u64().unwrap());
        assert!(lines[line - 1..].concat().starts_with(got), "{h}");
        // it ends before the next heading of its level or above
        let next = toc.iter().find(|n| n["line"].as_u64() > h["line"].as_u64() && n["level"].as_u64() <= h["level"].as_u64());
        let end = next.map_or(lines.len(), |n| n["line"].as_u64().unwrap() as usize - 1);
        assert_eq!(got, lines[line - 1..end].concat(), "{h}");
    }
    for id in ["setup", "#setup", "{#setup}"] {
        assert_eq!(text(&fx, json!({"paths": ["docs/guide.md"], "section": id})), text(&fx, json!({"paths": ["docs/guide.md"], "lines": "9-22"})), "{id}");
    }
    let e = read(&fx, json!({"paths": ["docs/guide.md"], "section": "nothing"})).unwrap_err();
    assert_eq!(e["code"], "not_found");
    fx.write("docs/twice.md", "# Same\na\n# Same\nb\n");
    let e = read(&fx, json!({"paths": ["docs/twice.md"], "section": "same"})).unwrap_err();
    assert_eq!((e["code"].as_str(), e["candidates"].as_array().map(Vec::len)), (Some("ambiguous"), Some(2)), "{e}");
}

#[test]
fn long_and_many_files_come_in_parts_without_loss() {
    let fx = docs();
    let mut want = Vec::new();
    for i in 0..files::MAX_PATHS {
        let t: String = (0..i * 20).map(|n| format!("{n} {}\n", GUIDE.lines().nth(6).unwrap())).collect();
        fx.write(&format!("docs/many/{i:02}.txt"), &t);
        want.push((format!("docs/many/{i:02}.txt"), t));
    }
    let paths: Vec<&str> = want.iter().map(|w| w.0.as_str()).collect();
    for max in [1, 700, 5000, 0] {
        let mut got: std::collections::BTreeMap<String, String> = Default::default();
        let mut args = json!({"paths": paths, "max_bytes": max});
        loop {
            let v = read(&fx, args.clone()).unwrap();
            let size: usize = v["files"].as_array().unwrap().iter().map(|f| f["text"].as_str().unwrap().len()).sum();
            assert!(max == 0 || size <= max.max(4), "{size} bytes for {max}");
            for f in v["files"].as_array().unwrap() {
                got.entry(f["path"].as_str().unwrap().into()).or_default().push_str(f["text"].as_str().unwrap());
            }
            if v["next"].is_null() {
                break;
            }
            assert_ne!((&v["next"]["paths"], &v["next"]["offset"]), (&args["paths"], &args["offset"]), "it moves on");
            (args["paths"], args["offset"]) = (v["next"]["paths"].clone(), v["next"]["offset"].clone());
            if max == 1 && got.len() > 1 {
                break;
            }
        }
        if max != 1 {
            assert_eq!(got.into_iter().collect::<Vec<_>>(), want, "max_bytes {max}");
        }
    }
    // the headings too, and nothing makes an answer endless
    let toc: String = (0..500).map(|n| format!("# Heading {n}\n")).collect();
    let big = "0123456789abcde\n".repeat(files::MAX_ANSWER / 16 * 2 + 5);
    fx.write("docs/toc.md", &toc);
    fx.write("docs/big.txt", &big);
    let list = |v: &Value| -> Vec<String> {
        let all = v["files"].as_array().unwrap().iter().flat_map(|f| f["toc"].as_array().unwrap().clone());
        all.map(|h| h["heading"].as_str().unwrap().to_string()).collect()
    };
    let (mut got, mut args) = (Vec::new(), json!({"paths": ["docs/toc.md", "docs/toc.md"], "toc": true, "max_bytes": 3000}));
    loop {
        let v = read(&fx, args.clone()).unwrap();
        assert!(v.to_string().len() < 4000, "{}", v.to_string().len());
        got.extend(list(&v));
        if v["next"].is_null() {
            break;
        }
        (args["paths"], args["offset"]) = (v["next"]["paths"].clone(), v["next"]["offset"].clone());
    }
    assert_eq!(got, (0..1000).map(|n| format!("Heading {}", n % 500)).collect::<Vec<_>>());
    let (mut got, mut offset) = (String::new(), json!(0));
    while !offset.is_null() {
        let v = read(&fx, json!({"paths": ["docs/big.txt"], "max_bytes": 0, "offset": offset})).unwrap();
        let t = v["files"][0]["text"].as_str().unwrap();
        assert!(t.len() <= files::MAX_ANSWER);
        got.push_str(t);
        offset = v["next"]["offset"].clone();
    }
    assert!(got == big);
    // a section reads on with the same arguments
    let whole = text(&fx, json!({"paths": ["docs/guide.md"], "section": "setup"}));
    let (mut got, mut offset) = (String::new(), json!(0));
    while !offset.is_null() {
        let v = read(&fx, json!({"paths": ["docs/guide.md"], "section": "setup", "max_bytes": 20, "offset": offset})).unwrap();
        got.push_str(v["files"][0]["text"].as_str().unwrap());
        offset = v["next"]["offset"].clone();
    }
    assert_eq!(got, whole);
    // one file that is missing does not cost the others
    let v = read(&fx, json!({"paths": ["docs/gone.md", "docs/guide.md"]})).unwrap();
    assert_eq!((&v["files"][0]["error"]["code"], &v["files"][1]["text"]), (&json!("not_found"), &json!(guide())));
    for bad in [json!([]), json!(vec!["docs/guide.md"; files::MAX_PATHS + 1])] {
        assert_eq!(read(&fx, json!({"paths": bad})).unwrap_err()["code"], "invalid_argument");
    }
}

#[test]
fn only_open_folders_are_read() {
    let fx = opened("roots = [\"docs\", \"build/memories/out\"]\nexclude = [\"docs/private\"]");
    for (p, t) in [
        ("docs/private/a.md", "x"),
        ("docs/memories/a.md", "x"),
        ("docs/.git/config", "x"),
        ("docs/.seogo/a.md", "x"),
        ("docs/.env", "x"),
        ("docs/.env.local", "x"),
        ("docs/server.pem", "x"),
        ("docs/id_rsa", "x"),
        ("docs/token", "x"),
        ("docs/api-tokens.json", "x"),
        ("docs/rooms.toml", "x"),
        ("docs/secrets/a.md", "x"),
        ("docs/token-costs.md", "open"),
        ("build/memories/out/a.md", "open"),
        ("build/memories/a.md", "x"),
        ("docsy/a.md", "x"),
    ] {
        fx.write(p, t);
        if t == "open" {
            assert_eq!(text(&fx, json!({"paths": [p]})), "open", "{p}");
        } else {
            assert_eq!(code(&fx, p), "forbidden_path", "{p}");
        }
    }
    for p in [
        "docs/prod.env",
        "docs/AuthKey.p8",
        "docs/me.asc",
        "docs/.pgpass",
        "docs/.docker/config.json",
        "docs/.kube/config",
        "docs/infra.tfstate",
        "docs/infra.tfstate.backup",
        "docs/server.key.bak",
        "docs/server.key~",
        "docs/my-service-account.json",
    ] {
        fx.write(p, "x");
        assert_eq!(code(&fx, p), "forbidden_path", "{p}");
    }
    for p in ["docs/config.json", "docs/keys.md", "docs/environment.txt", "docs/plan.md.bak"] {
        fx.write(p, "open");
        assert_eq!(text(&fx, json!({"paths": [p]})), "open", "{p}");
    }
    // the same answer when there is no such file: it does not say which exist
    let e = |p: &str| read(&fx, json!({"paths": [p]})).unwrap_err();
    assert_eq!(e("docs/.env")["message"].as_str().unwrap().replace(".env", "?"), e("docs/.env9")["message"].as_str().unwrap().replace(".env9", "?"));
    for p in
        ["people/0001-ada/PROFILE.md", "seogo.toml", "docs/../seogo.toml", "docs/./private/a.md", "../secrets/token", "docs/DOCS~1/a.md", "docs", "docs/", ""]
    {
        assert!(matches!(code(&fx, p).as_str(), "forbidden_path" | "invalid_argument"), "{p}");
    }
    let abs = fx.root().join("docs/guide.md");
    assert_eq!(code(&fx, abs.to_str().unwrap()), "invalid_argument");
    assert_eq!(code(&fx, "docs/gone.md"), "not_found");
    // another way to write a closed place does not say it either
    for p in ["docs/./private/a.md", "docs/./private/gone.md", "docs//private/a.md", "docs//private/gone.md"] {
        assert_eq!(code(&fx, p), "invalid_argument", "{p}");
    }
    if cfg!(windows) {
        assert_eq!(code(&fx, "DOCS/Private/a.md"), "forbidden_path");
        let v = read(&fx, json!({"paths": ["DOCS/GUIDE.md"]})).unwrap();
        assert_eq!(v["files"][0]["path"], "docs/guide.md", "named as on disk");
    }
}

/// A Mac may name a folder with decomposed characters; a person writes the
/// settings with composed ones.
#[test]
fn a_closed_name_is_closed_in_both_ways_to_write_it() {
    // "geu" and "jib" in Korean, and an accent
    for (one, two) in [("\u{adf8}\u{c9d1}", "\u{1100}\u{1173}\u{110c}\u{1175}\u{11b8}"), ("caf\u{e9}", "cafe\u{301}")] {
        for (set, disk) in [(one, two), (two, one)] {
            let fx = opened(&format!("roots = [\"docs\"]\nexclude = [\"docs/{set}\"]"));
            fx.write("seogo.toml", &fx.read("seogo.toml").replacen("exclude = [\".git\"", &format!("exclude = [\"x{set}\", \".git\""), 1));
            for dir in [format!("docs/{disk}"), format!("docs/x{disk}"), format!("docs/sub/x{disk}")] {
                fx.write(&format!("{dir}/a.md"), "closed");
                assert_eq!(code(&fx, &format!("{dir}/a.md")), "forbidden_path", "{dir:?}");
            }
            assert_eq!(paths(&find(&fx, json!({}))), ["docs/guide.md"]);
            let warnings = seogo::tools::check(&fx.ws).unwrap()["warnings"].to_string();
            assert!(!warnings.contains("files."), "the setting does close it: {warnings}");
        }
    }
}

#[test]
fn a_file_is_read_by_either_way_to_write_its_name() {
    let fx = docs();
    // on disk decomposed, asked for composed, and the other way round
    for (disk, asked) in [("docs/cafe\u{301}/re\u{301}.md", "docs/caf\u{e9}/r\u{e9}.md"), ("docs/\u{adf8}.md", "docs/\u{1100}\u{1173}.md")] {
        fx.write(disk, disk);
        let v = read(&fx, json!({"paths": [asked]})).unwrap();
        // a Mac's file system may give either name back
        assert_eq!(v["files"][0]["text"], disk, "{v}");
    }
    assert_eq!(code(&fx, "docs/caf\u{e9}/no.md"), "not_found");
    // links stay links, whatever their name is written like
    fx.write("rooms/x.md", "closed");
    link(&fx.root().join("rooms"), &fx.root().join("docs/e\u{301}"));
    assert_eq!((code(&fx, "docs/\u{e9}/x.md"), code(&fx, "docs/\u{e9}/no.md")), ("forbidden_path".into(), "forbidden_path".into()));
}

#[test]
fn a_link_in_a_closed_folder_is_not_told_from_nothing() {
    let fx = opened("roots = [\"docs\"]\nexclude = [\"docs/private\"]");
    fx.write("docs/sub/x.md", "open");
    fx.write("docs/private/a.md", "closed");
    link(&fx.root().join("docs/sub"), &fx.root().join("docs/private/in"));
    link(&fx.root().join("docs/sub"), &fx.root().join("rooms/in"));
    for (there, not) in [("docs/private/in/x.md", "docs/private/no/x.md"), ("rooms/in/x.md", "rooms/no/x.md")] {
        let e = |p: &str| read(&fx, json!({"paths": [p]})).unwrap_err().to_string().replace("/no/", "/in/");
        assert_eq!(e(there), e(not));
    }
}

#[test]
fn a_setting_that_does_nothing_is_a_warning() {
    let fx = opened("roots = [\"docs\", \"dosc\", \"in\"]\nexclude = [\"docs/private\", \"docs/privat\", \"rooms\"]");
    fx.write("docs/private/a.md", "x");
    link(&fx.root().join("rooms"), &fx.root().join("in"));
    let v = seogo::tools::check(&fx.ws).unwrap();
    let mut got: Vec<&str> = v["warnings"].as_array().unwrap().iter().filter_map(|w| w.as_str()?.strip_prefix("files.")?.split('"').nth(1)).collect();
    got.sort();
    assert_eq!((got, &v["ok"]), (vec!["docs/privat", "dosc", "in", "rooms"], &json!(true)), "{v}");
    // the other way round it closes everything, which must not sound like nothing
    for exclude in ["docs", "docs/open"] {
        let fx = opened(&format!("roots = [\"docs/open\"]\nexclude = [\"{exclude}\"]"));
        fx.write("docs/open/a.md", "x");
        assert_eq!(code(&fx, "docs/open/a.md"), "forbidden_path");
        let w = seogo::tools::check(&fx.ws).unwrap()["warnings"].to_string();
        assert!(w.contains("closes all of files.roots docs/open") && !w.contains("closes nothing"), "{w}");
    }
}

#[test]
fn links_are_not_followed() {
    let fx = docs();
    fx.write("people/x.md", "closed");
    fx.write("docs/sub/x.md", "open");
    // also not to a place that is open
    for (to, name) in [("people", "docs/out"), ("docs/sub", "docs/in")] {
        link(&fx.root().join(to), &fx.root().join(name));
        assert!(fx.root().join(name).join("x.md").is_file(), "the link works");
        assert_eq!(code(&fx, &format!("{name}/x.md")), "forbidden_path");
    }
    assert_eq!(paths(&find(&fx, json!({}))), ["docs/guide.md", "docs/sub/x.md"]);
}

fn link(to: &std::path::Path, at: &std::path::Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(to, at).unwrap();
    // a junction needs no rights, unlike a symbolic link
    #[cfg(windows)]
    assert!(std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(plain(at)).arg(plain(to)).output().unwrap().status.success());
}

#[cfg(windows)]
fn plain(p: &std::path::Path) -> String {
    seogo::util::display_path(p)
}

#[test]
fn nothing_is_open_by_default() {
    for files in ["", "roots = []"] {
        let fx = opened(files);
        assert_eq!(code(&fx, "docs/guide.md"), "unavailable", "{files:?}");
    }
    for bad in ["roots = [\".\"]", "roots = [\"../x\"]", "roots = [\"docs/.git\"]", "roots = [\"*\"]", "exclude = [\"/x\"]", "root = [\"docs\"]"] {
        let fx = opened(bad);
        assert!(fx.ws.config().is_err(), "{bad}");
    }
}

#[test]
fn secrets_in_a_text_are_not_shown() {
    let fx = docs();
    // not written out here, or the leak check would find them in this file
    let key = format!("-----BEGIN {} KEY-----\nabc\ndef\n-----END {} KEY-----", "PRIVATE", "PRIVATE");
    let before = format!("one\npassword: {}\nthree\n{key}\nlast\n", "hunter2hunter2");
    fx.write("docs/notes.md", &before);
    let v = read(&fx, json!({"paths": ["docs/notes.md"]})).unwrap();
    let t = v["files"][0]["text"].as_str().unwrap();
    assert_eq!(v["files"][0]["hidden_lines"], 5, "{v}");
    let got: Vec<&str> = t.lines().filter(|l| *l != seogo::secrets::HIDDEN).collect();
    assert_eq!((got, t.lines().count()), (vec!["one", "three", "last"], before.lines().count()));
    assert_eq!(text(&fx, json!({"paths": ["docs/notes.md"], "lines": "6"})), format!("{}\n", seogo::secrets::HIDDEN), "also when only that part is asked for");
}

#[test]
fn what_is_no_text_is_named() {
    let fx = docs();
    let put = |name: &str, bytes: &[u8]| std::fs::write(fx.root().join("docs").join(name), bytes).unwrap();
    put("a.png", b"\x89PNG");
    put("a.bin", b"a\0b");
    put("latin.txt", b"caf\xe9");
    put("wide.txt", &[&[0xff, 0xfe][..], &"wide\r\ntext".encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>()].concat());
    put("crlf.txt", b"\xef\xbb\xbfa\r\nb\r\n");
    let one = |name: &str| read(&fx, json!({"paths": [format!("docs/{name}")]})).unwrap()["files"][0].clone();
    for (name, why) in [("a.png", "image"), ("a.bin", "not text"), ("latin.txt", "not UTF-8 text")] {
        let v = one(name);
        assert_eq!((v["no_text"].as_str(), v.get("text")), (Some(why), None), "{v}");
        assert!(std::path::Path::new(v["absolute_path"].as_str().unwrap()).is_file(), "{v}");
        assert!(v["bytes"].as_u64().unwrap() > 0 && v["modified"].as_str().unwrap().ends_with('Z'));
    }
    assert_eq!((one("wide.txt")["text"].as_str(), one("crlf.txt")["text"].as_str()), (Some("wide\ntext"), Some("a\nb\n")));
    assert_eq!(read(&fx, json!({"paths": ["docs/a.png"], "lines": "1"})).unwrap_err()["code"], "invalid_argument");
}

#[test]
fn an_edit_is_seen_at_once() {
    let fx = docs();
    for i in 0..50 {
        // the same size, within the time resolution of the file system
        fx.write("docs/a.md", &format!("{i:02}"));
        assert_eq!(text(&fx, json!({"paths": ["docs/a.md"]})), format!("{i:02}"));
    }
}

// ------------------------------------------------------------------ file_find

fn find_in(fx: &common::Fx, args: Value, time: std::time::Duration) -> Result<Value, Value> {
    let r: files::FileFindReq = serde_json::from_value(args).unwrap();
    files::find(&fx.ws, &r, 40_000, time).map_err(|e| serde_json::from_str::<Value>(&e.to_string()).unwrap()["error"].clone())
}

fn find(fx: &common::Fx, args: Value) -> Value {
    find_in(fx, args.clone(), files::FIND_TIME).unwrap_or_else(|e| panic!("{args}: {e}"))
}

/// The hits as (path, line).
fn at(v: &Value) -> Vec<(String, u64)> {
    v["hits"].as_array().unwrap().iter().map(|h| (h["path"].as_str().unwrap().to_string(), h["line"].as_u64().unwrap_or(0))).collect()
}

fn paths(v: &Value) -> Vec<String> {
    at(v).into_iter().map(|h| h.0).collect()
}

#[test]
fn names_are_found_by_glob_folder_or_name() {
    let fx = docs();
    for p in ["docs/a.md", "docs/b.txt", "docs/sub/a.md", "docs/sub/deep/c.md", "docs/subs/d.md", "docs/.env", "docs/api-token.json", "people/x.md"] {
        fx.write(p, "x");
    }
    let all = ["docs/a.md", "docs/b.txt", "docs/guide.md", "docs/sub/a.md", "docs/sub/deep/c.md", "docs/subs/d.md"];
    let v = find(&fx, json!({}));
    assert_eq!((paths(&v), &v["total"]), (all.map(String::from).to_vec(), &json!(6)), "closed names are not shown: {v}");
    assert!(v["hits"][0]["bytes"] == 1 && v["hits"][0]["modified"].is_string());
    for (path, want) in [
        ("docs", &all[..]),
        ("docs/", &all[..]),
        ("docs/sub", &all[3..5]),
        ("docs/sub/a.md", &all[3..4]),
        ("docs/*.md", &[all[0], all[2]][..]),
        ("docs/**/*.md", &[all[0], all[2], all[3], all[4], all[5]][..]),
        ("docs/sub/**", &all[3..5]),
        ("a.md", &[all[0], all[3]][..]),
        ("*.txt", &all[1..2]),
        ("**/c.md", &all[4..5]),
        ("*/sub/a.md", &all[3..4]),
    ] {
        assert_eq!(paths(&find(&fx, json!({"path": path}))), want, "{path}");
    }
    // a place nobody looks at is not "nothing found", and it is not said whether it is there
    for p in ["people/*.md", "nothing/**", "people/x.md", "people/gone.md"] {
        let e = find_in(&fx, json!({"path": p, "text": "x"}), files::FIND_TIME).unwrap_err();
        assert!(e["code"] == "forbidden_path" && e["hint"].as_str().unwrap().contains("docs"), "{p}: {e}");
    }
    let note = |p: &str| {
        let v = find(&fx, json!({"path": p, "text": "x"}));
        assert_eq!((&v["total"], &v["files_scanned"]), (&json!(0), &json!(0)), "{p}");
        v["note"].as_str().unwrap().replace(p, "?")
    };
    for p in ["people", "docs/gone", "docs/gone/**", "docs/.env", "docs/secrets/**", "gone.md"] {
        assert_eq!(note(p), note("docs/no.md"), "{p}");
    }
    assert!(note("people").contains("open folders: docs"));
    assert!(find(&fx, json!({"path": "docs/*.md", "text": "not there"})).get("note").is_none(), "somebody did look");
    for bad in ["../x", "/docs", "c:x", "docs\\a.md", "docs/../people", ""] {
        assert_eq!(find_in(&fx, json!({"path": bad}), files::FIND_TIME).unwrap_err()["code"], "invalid_argument", "{bad}");
    }
    let v = find(&fx, json!({"limit": 4}));
    assert_eq!((paths(&v).len(), &v["total"], &v["next"]["offset"]), (4, &json!(6), &json!(4)));
    assert_eq!(paths(&find(&fx, json!({"limit": 4, "offset": 4}))), all[4..]);
}

#[test]
fn a_root_that_cannot_be_searched_is_named() {
    let fx = opened("roots = [\"docs\", \"wiki\", \"gone\", \"in\"]");
    fx.write("wiki/docs", "a file with the name of a folder");
    link(&fx.root().join("docs"), &fx.root().join("in"));
    let v = find(&fx, json!({"text": "folder"}));
    let skipped: Vec<&str> = v["skipped"].as_array().unwrap().iter().map(|s| s["path"].as_str().unwrap()).collect();
    assert_eq!((skipped, v["total"].as_u64() > Some(0)), (vec!["gone", "in"], true), "{v}");
    // the name of an open folder is only that folder
    let v = find(&fx, json!({"path": "docs"}));
    assert_eq!((paths(&v), v.get("skipped")), (vec!["docs/guide.md".to_string()], None), "{v}");
    let v = find(&fx, json!({"path": "gone"}));
    assert!(v["skipped"][0]["path"] == "gone" && v["note"].is_string(), "{v}");
}

#[test]
fn every_line_with_the_text_is_found() {
    let fx = docs();
    let word = GUIDE.lines().nth(10).unwrap().split(' ').next().unwrap(); // two Korean syllables
    let mut all = std::collections::BTreeMap::from([("docs/guide.md".to_string(), guide())]);
    for i in 0..60 {
        let t: String = (0..i).map(|n| if n % 7 == i % 5 { format!("{n} a.b {word}{word} (x)\r\n") } else { format!("{n} acb A.B\r\n") }).collect();
        let p = format!("docs/f{}/{i}.md", i % 9);
        fx.write(&p, &t);
        all.insert(p, t);
    }
    let lines = |ok: &dyn Fn(&str) -> bool| -> Vec<(String, u64)> {
        all.iter().flat_map(|(p, t)| t.lines().enumerate().filter(|(_, l)| ok(l)).map(|(i, _)| (p.clone(), i as u64 + 1))).collect()
    };
    let phrase = format!("a.b {word}");
    for (args, want) in [
        (json!({"text": word}), lines(&|l| l.contains(word))),
        (json!({"text": phrase}), lines(&|l| l.contains(&phrase))),
        (json!({"text": "a.b"}), lines(&|l| l.contains("a.b"))),
        (json!({"text": "(x)"}), lines(&|l| l.contains("(x)"))),
        (json!({"text": "a.b", "regex": true}), lines(&|l| l.contains("a.b") || l.contains("acb"))),
        (json!({"text": "^1 .*B$", "regex": true}), lines(&|l| l.starts_with("1 ") && l.ends_with('B'))),
        (json!({"text": "not there"}), vec![]),
    ] {
        // in pages, together everything and nothing twice
        let (mut got, mut offset) = (Vec::new(), json!(0));
        while !offset.is_null() {
            let mut a = args.clone();
            (a["offset"], a["limit"], a["max_bytes"]) = (offset, json!(37), json!(1500));
            let v = find(&fx, a);
            assert!(v["hits"].to_string().len() <= 1500);
            assert_eq!((v["total"].as_u64(), &v["files_scanned"]), (Some(want.len() as u64), &json!(all.len())), "the total is known on every page");
            got.extend(at(&v));
            offset = v["next"]["offset"].clone();
        }
        let mut want = want;
        want.sort();
        got.sort();
        assert_eq!(got, want, "{args}");
    }
    let v = find(&fx, json!({"text": word, "path": "guide.md", "context": 2, "limit": 1}));
    let n = v["hits"][0]["line"].as_u64().unwrap() as usize;
    let g = guide();
    let l: Vec<&str> = g.lines().collect();
    assert_eq!((&v["hits"][0]["before"], &v["hits"][0]["after"]), (&json!(l[n - 3..n - 1]), &json!(l[n..n + 2])));
    for bad in [json!({"text": ""}), json!({"text": "a\nb"}), json!({"text": "(", "regex": true}), json!({"regex": true}), json!({"text": "a", "context": 11})]
    {
        assert_eq!(find_in(&fx, bad.clone(), files::FIND_TIME).unwrap_err()["code"], "invalid_argument", "{bad}");
    }
}

#[test]
fn composed_and_decomposed_text_are_the_same() {
    let fx = docs();
    let (one, two) = ("caf\u{e9}", "cafe\u{301}");
    fx.write("docs/one.md", one);
    fx.write("docs/two.md", two);
    for t in [one, two] {
        let v = find(&fx, json!({"text": t}));
        assert_eq!(paths(&v), ["docs/one.md", "docs/two.md"]);
        assert_eq!(v["hits"][1]["text"], two, "shown as it is in the file");
    }
    // the shown piece of a long line has the hit, also when the line gets shorter with composed characters
    fx.write("docs/long.txt", &format!("{}needle{}", two.repeat(5000), two.repeat(5000)));
    let v = find(&fx, json!({"text": "needle"}));
    assert!(v["hits"][0]["text"].as_str().unwrap().contains("needle"), "{v}");
}

#[test]
fn a_search_says_what_it_did_not_look_at() {
    let cfg = "roots = [\"docs\"]\nmax_file_mb = 1";
    let fx = opened(cfg);
    fx.write("docs/big.txt", &"needle\n".repeat(160_000));
    fx.write("docs/a.png", "needle");
    fx.write("docs/small.txt", "needle\n");
    std::fs::write(fx.root().join("docs/latin.txt"), b"needle caf\xe9").unwrap();
    fx.write("docs/.env", "needle");
    let v = find(&fx, json!({"text": "needle"}));
    assert_eq!((paths(&v), &v["files_scanned"], &v["no_text"]), (vec!["docs/small.txt".to_string()], &json!(2), &json!({"image": 1})), "{v}");
    let skipped: Vec<&str> = v["skipped"].as_array().unwrap().iter().map(|s| s["path"].as_str().unwrap()).collect();
    assert_eq!((skipped, &v["skipped_files"]), (vec!["docs/big.txt", "docs/latin.txt"], &json!(2)));
    assert!(v.get("incomplete").is_none());
    let v = find_in(&fx, json!({"text": "needle"}), std::time::Duration::ZERO).unwrap();
    assert!(v["incomplete"].is_string(), "{v}");
}

#[test]
fn a_search_cannot_guess_a_secret() {
    let fx = docs();
    fx.write("docs/notes.md", &format!("one\npassword: {}\nthree\n", "hunter2hunter2"));
    for t in ["hunter2", "password", "looks like a secret"] {
        let v = find(&fx, json!({"text": t}));
        assert_eq!((&v["total"], v.get("hidden_lines")), (&json!(0), None), "{t}: {v}");
    }
    let v = find(&fx, json!({"text": "three", "context": 1}));
    assert_eq!((&v["hits"][0]["line"], &v["hits"][0]["before"], &v["hidden_lines"]), (&json!(3), &json!([seogo::secrets::HIDDEN]), &json!(1)));
}

#[test]
fn a_long_line_is_shown_in_part() {
    let fx = docs();
    fx.write("docs/data.json", &format!("{}needle{}", "\u{e9}".repeat(50_000), "y".repeat(50_000)));
    let v = find(&fx, json!({"text": "needle"}));
    let t = v["hits"][0]["text"].as_str().unwrap();
    assert!(t.contains("needle") && t.len() < 700, "{}", t.len());
}

/// What the file tools and a catalog say, without what is only about the file on disk.
fn seen(ws: &Workspace) -> (Vec<Value>, Value, Value) {
    let find = |args: Value| {
        let mut v = files::find(ws, &serde_json::from_value(args).unwrap(), 0, files::FIND_TIME).unwrap();
        v.as_object_mut().unwrap().remove("unsaved_note");
        for h in v["hits"].as_array_mut().unwrap() {
            let h = h.as_object_mut().unwrap();
            h.remove("unsaved");
            h.remove("modified");
        }
        v
    };
    let all = find(json!({}));
    let text = |h: &Value| {
        let r = serde_json::from_value(json!({"paths": [h["path"]]})).unwrap();
        let mut f = files::read(ws, &r, 0).unwrap()["files"][0].clone();
        assert_eq!(f["bytes"], h["bytes"], "{f}");
        f.as_object_mut().unwrap().retain(|k, _| k != "unsaved" && k != "modified");
        f
    };
    (all["hits"].as_array().unwrap().iter().map(text).collect(), find(json!({"text": "(?i)delta|alpha|note", "regex": true})), all)
}

fn photo(ws: &Workspace, args: Value) -> Value {
    let mut args = args;
    args["kind"] = json!("photo");
    seogo::catalog::of(ws, &serde_json::from_value(args).unwrap()).unwrap().unwrap()
}

/// With `[accept]` a write is answered before its file has it. Nobody gets the old text
/// without being told: the answers are those of the time after saving.
#[test]
fn what_is_answered_and_not_saved_is_shown_and_named() {
    let fx = opened("roots = [\"docs\", \"wiki\", \"made\"]\n\n[[resources.catalogs]]\nname = \"photo\"\nfile = \"docs/photos.json\"\nitems = \"[]\"\n");
    fx.write("docs/old.md", "An old note.\n");
    fx.write("docs/log.md", "one note\n");
    let list = |names: &[&str]| json!(names.iter().map(|n| json!({"path": format!("docs/{n}")})).collect::<Vec<_>>()).to_string();
    let (before, after) = (list(&["a.svg", "gone.svg"]), list(&["a.svg", "gone.svg", "new.svg"]));
    fx.write("docs/photos.json", &before);
    // a name in two spellings: with a combining accent, and composed
    let (apart, composed) = ("docs/caf\u{65}\u{301}.md", "docs/caf\u{e9}.md");
    fx.write(apart, "Coffee.\n");
    fx.write("docs/a.svg", "<svg/>");
    fx.write("docs/gone.svg", "<svg/>");
    let ws = std::sync::Arc::new(Workspace::open(fx.root(), None).unwrap());
    let long = std::time::Duration::from_secs(3600);
    let s = Saver::start(&ws, Settings { quiet: long, max_delay: long, dir: None }, true).unwrap();
    let hr = common::hr();
    let o = WriteOpts { caller: &hr, dry_run: false, confirm: None };
    wiki::page_create(&ws, "Delta Plan", "# Delta\n\nLinks to [[Alpha]].", None, &o).unwrap();
    wiki::page_update(&ws, "Alpha", "# Alpha\n\nA new note.\n", &o).unwrap();
    wiki::page_move(&ws, "Beta", &PageMove { slug: Some("beta-two"), ..Default::default() }, &o).unwrap();
    let put = |path: &str, before: Option<&str>, after: &str| FileOp::Put { path: path.into(), before: before.map(String::from), after: after.into() };
    let gone = |path: &str, before: &str| FileOp::Remove { path: path.into(), before: before.into() };
    let write = Accept {
        op: "1".into(),
        records: false,
        at: seogo::util::now_rfc3339(),
        date: "2026-01-05".into(),
        request: None,
        tool: "test_write".into(),
        room: "HR".into(),
        actor: "t".into(),
        targets: Vec::new(),
        confirm: None,
        files: vec![
            put("made/deep/first.md", None, "The first note here.\n"),
            put("docs/photos.json", Some(&before), &after),
            put("docs/new.svg", None, "<svg></svg>"),
            gone("docs/gone.svg", "<svg/>"),
            gone(apart, "Coffee.\n"),
            put(composed, None, "Coffee note.\n"),
            put("docs/.env", None, "note for nobody\n"),
            gone("docs/old.md", "An old note.\n"),
            FileOp::Line { path: "docs/log.md".into(), line: "two notes".into(), replace: Vec::new() },
        ],
        answer: json!({}),
    };
    s.accept(s.number(), write).unwrap();

    let raw = |path: &str| files::read(&ws, &serde_json::from_value(json!({"paths": [path]})).unwrap(), 0);
    let v = raw("wiki/pages/alpha.md").unwrap();
    assert!(v["files"][0]["text"].as_str().unwrap().contains("A new note.") && !fx.read("wiki/pages/alpha.md").contains("A new note."), "{v}");
    assert!(v["files"][0]["unsaved"] == true && v["files"][0]["modified"].is_string(), "{v}");
    assert!(v["unsaved_note"].as_str().unwrap().contains("do not write them again"), "{v}");
    assert!(raw("wiki/index.md").unwrap()["files"][0]["text"].as_str().unwrap().contains("(pages/delta-plan.md)"));
    assert!(raw("docs/guide.md").unwrap().get("unsaved_note").is_none());
    for old in ["docs/old.md", "wiki/pages/beta.md"] {
        assert!(fx.root().join(old).is_file());
        assert_eq!(raw(old).unwrap_err().code(), "not_found", "{old}");
    }
    assert!(raw(composed).unwrap()["files"][0]["text"].as_str().unwrap().contains("Coffee note."));
    assert_eq!(raw(apart).unwrap_err().code(), "not_found");
    // a closed file stays closed, also while it waits
    assert_eq!(raw("docs/.env").unwrap_err().code(), "forbidden_path");
    assert!(!seen(&ws).2.to_string().contains(".env"));
    if cfg!(windows) {
        assert_eq!(raw("docs/OLD.md").unwrap_err().code(), "not_found");
        assert_eq!(raw("Wiki/Pages/ALPHA.md").unwrap()["files"][0]["unsaved"], true);
    }
    let v = files::find(&ws, &serde_json::from_value(json!({"path": "made/**", "text": "first note"})).unwrap(), 0, files::FIND_TIME).unwrap();
    assert!(v["total"] == 1 && v["hits"][0]["unsaved"] == true && v["unsaved_note"].is_string() && v.get("skipped").is_none(), "{v}");
    // the list of a catalog, and its files: one is picked when it can be opened
    let v = photo(&ws, json!({}));
    let there: Vec<&Value> = v["resources"].as_array().unwrap().iter().map(|r| &r["exists"]).collect();
    assert_eq!(there, [true, false, true], "{v}");
    assert!(v["resources"][2]["note"].as_str().unwrap().contains("workspace_flush"), "{v}");
    let picks = |ws: &Workspace| photo(ws, json!({"pick": 3}))["resources"].as_array().unwrap().len();
    assert_eq!(picks(&ws), 1);
    // another process, which only sees the log
    let other = Workspace::open(fx.root(), None).unwrap();
    let waiting = seen(&ws);
    assert_eq!(seen(&other), waiting);
    assert_eq!(picks(&other), 1);

    let r = s.flush(&ws, PATIENCE);
    assert!(r["ok"] == true && r["conflicts"] == 0, "{r}");
    assert_eq!(seen(&ws), waiting);
    assert_eq!(seen(&other), waiting);
    assert!(raw("wiki/pages/alpha.md").unwrap()["files"][0].get("unsaved").is_none());
    assert_eq!(picks(&ws), 2);
    s.stop(&ws, PATIENCE);
}
