//! Regression tests for release blockers: write safety, paths and transactions.
mod common;
use seogo::txn::{self, Context, Plan};

fn ctx(root: &std::path::Path) -> Context<'_> {
    Context { root, audit_log: ".seogo/audit.jsonl", actor: "t", room: "r", tool: "test", targets: vec![], protected: &[] }
}

/// a diff over 20 KB of Korean text must not panic on a char boundary.
#[test]
fn long_multibyte_diff_does_not_panic() {
    // 3-byte characters; 20000 is not a multiple of 3 so a byte cut lands mid-char
    let before = "\u{AC00}".repeat(9000) + "\n";
    let after = "\u{B098}".repeat(9000) + "\n";
    let d = txn::line_diff(Some(before.as_bytes()), Some(after.as_bytes())).text;
    assert!(d.ends_with("(diff truncated)\n"), "{}", &d[d.len() - 40..]);
    assert!(d.len() <= 20100);
}

/// when rollback cannot restore a file, the backup is kept and named.
#[test]
fn failed_rollback_keeps_backup() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(root.join("a.md"), "old\n").unwrap();
    let mut plan = Plan::default();
    plan.put(root, "a.md", Some(b"new\n".to_vec())).unwrap();
    let path = root.join("a.md");
    let err = plan
        .apply(&ctx(root), || {
            // make the restore impossible: a non-empty folder where the file was
            std::fs::remove_file(&path).unwrap();
            std::fs::create_dir(&path).unwrap();
            std::fs::write(path.join("x"), "x").unwrap();
            Err("boom".into())
        })
        .unwrap_err();
    assert!(err.contains("backup kept"), "{err}");
    let txn_dir = root.join(".seogo/local/txn");
    let kept: Vec<_> = std::fs::read_dir(&txn_dir).unwrap().collect();
    assert_eq!(kept.len(), 1, "backup folder must survive");
    let backup = kept[0].as_ref().unwrap().path().join("0");
    assert_eq!(std::fs::read_to_string(backup).unwrap(), "old\n");
    // leftovers are reported
    assert_eq!(txn::leftovers(root).len(), 1);
}

/// the audit entry is written before files change, and a rollback is audited.
#[test]
fn rollback_is_audited() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut plan = Plan::default();
    plan.put(root, "b.md", Some(b"x\n".to_vec())).unwrap();
    plan.apply(&ctx(root), || Err("no".into())).unwrap_err();
    let log = std::fs::read_to_string(root.join(".seogo/audit.jsonl")).unwrap();
    let lines: Vec<serde_json::Value> = log.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(lines.len(), 2, "{log}");
    assert_eq!(lines[1]["rolled_back"], true);
    assert!(!root.join("b.md").exists());
}

// ------------------------------------------------------------------ resources

use seogo::perms::Caller;
use seogo::write;
use serde_json::{Map, Value, json};

fn opts<'a>(c: &'a Caller, tool: &'a str) -> write::Opts<'a> {
    write::Opts { caller: c, tool, dry_run: false, confirm: None, date: None }
}

fn copy_args<'a>(src: &'a str) -> write::RegisterArgs<'a> {
    write::RegisterArgs { owner: "0003", kind: "file", path: None, source: Some(src), description: "" }
}

fn set_config(fx: &common::Fx, from: &str, to: &str) {
    let cfg = fx.read("seogo.toml");
    assert!(cfg.contains(from), "{from}");
    fx.write("seogo.toml", &cfg.replacen(from, to, 1));
}

#[test]
fn copy_from_outside_the_workspace_is_refused() {
    let fx = common::fixture();
    let c = common::hr();
    let secret = fx.dir.path().join("token");
    std::fs::write(&secret, "s3cret").unwrap();
    let e = write::resource_register(&fx.ws, &copy_args(secret.to_str().unwrap()), &opts(&c, "resource_register")).unwrap_err();
    assert!(e.contains("import_roots"), "{e}");
    let e = write::resource_register(&fx.ws, &copy_args("../token"), &opts(&c, "resource_register")).unwrap_err();
    assert!(e.contains("not allowed") || e.contains("import_roots"), "{e}");
    assert!(!fx.root().join("people/0003-cy/files").exists());
}

#[test]
fn copy_inside_workspace_or_import_root_works() {
    let fx = common::fixture();
    let c = common::hr();
    fx.write("inbox/report.txt", "hello");
    write::resource_register(&fx.ws, &copy_args("inbox/report.txt"), &opts(&c, "resource_register")).unwrap();
    assert_eq!(fx.read("people/0003-cy/files/report.txt"), "hello");
    // an explicit import root outside the workspace
    let imports = fx.dir.path().join("imports");
    std::fs::create_dir_all(&imports).unwrap();
    std::fs::write(imports.join("scan.txt"), "scan").unwrap();
    let root = imports.to_string_lossy().replace('\\', "/");
    set_config(&fx, "[resources]\n", &format!("[resources]\nimport_roots = [\"{root}\"]\nmax_bytes = 10\n"));
    write::resource_register(&fx.ws, &copy_args(imports.join("scan.txt").to_str().unwrap()), &opts(&c, "resource_register")).unwrap();
    // size limit
    std::fs::write(imports.join("big.txt"), "x".repeat(11)).unwrap();
    let e = write::resource_register(&fx.ws, &copy_args(imports.join("big.txt").to_str().unwrap()), &opts(&c, "resource_register")).unwrap_err();
    assert!(e.contains("max_bytes"), "{e}");
    // a folder next to the import root with a common prefix is not inside it
    let sibling = fx.dir.path().join("imports-evil");
    std::fs::create_dir_all(&sibling).unwrap();
    std::fs::write(sibling.join("x.txt"), "x").unwrap();
    let e = write::resource_register(&fx.ws, &copy_args(sibling.join("x.txt").to_str().unwrap()), &opts(&c, "resource_register")).unwrap_err();
    assert!(e.contains("import_roots"), "{e}");
}

#[test]
fn copy_through_a_symlink_is_refused() {
    let fx = common::fixture();
    let c = common::hr();
    let outside = fx.dir.path().join("outside.txt");
    std::fs::write(&outside, "secret").unwrap();
    std::fs::create_dir_all(fx.root().join("inbox")).unwrap();
    let link = fx.root().join("inbox/link.txt");
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(&outside, &link).is_ok();
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_file(&outside, &link).is_ok();
    if !made {
        eprintln!("symlinks not permitted here; skipping");
        return;
    }
    let e = write::resource_register(&fx.ws, &copy_args("inbox/link.txt"), &opts(&c, "resource_register")).unwrap_err();
    assert!(e.contains("symlink"), "{e}");
    let e = write::resource_register(&fx.ws, &copy_args(link.to_str().unwrap()), &opts(&c, "resource_register")).unwrap_err();
    assert!(e.contains("symlink") || e.contains("import_roots"), "{e}");
}

#[test]
fn replace_with_is_only_for_copies_and_checked() {
    let fx = common::fixture();
    let c = common::hr();
    fx.write("people/0001-ada/avatar.webp", "img");
    let a = write::RegisterArgs { owner: "0001", kind: "avatar", path: Some("people/0001-ada/avatar.webp"), source: None, description: "" };
    let id = write::resource_register(&fx.ws, &a, &opts(&c, "resource_register")).unwrap()["id"].as_str().unwrap().to_string();
    fx.write("inbox/new.webp", "new");
    let e = write::resource_update(&fx.ws, &id, None, Some("inbox/new.webp"), &opts(&c, "resource_update")).unwrap_err();
    assert!(e.contains("copied"), "{e}");
    fx.write("inbox/report.txt", "v1");
    let id2 = write::resource_register(&fx.ws, &copy_args("inbox/report.txt"), &opts(&c, "resource_register")).unwrap()["id"].as_str().unwrap().to_string();
    let outside = fx.dir.path().join("o.txt");
    std::fs::write(&outside, "o").unwrap();
    let e = write::resource_update(&fx.ws, &id2, None, Some(outside.to_str().unwrap()), &opts(&c, "resource_update")).unwrap_err();
    assert!(e.contains("import_roots"), "{e}");
    fx.write("inbox/report2.txt", "v2");
    write::resource_update(&fx.ws, &id2, None, Some("inbox/report2.txt"), &opts(&c, "resource_update")).unwrap();
    assert_eq!(fx.read("people/0003-cy/files/report.txt"), "v2");
}

// ------------------------------------------------------------------ node writes (H-1.4, H-2.4)

fn obj(v: Value) -> Map<String, Value> {
    v.as_object().unwrap().clone()
}

#[test]
fn create_only_writes_allowed_docs() {
    let fx = common::fixture();
    let c = common::hr();
    let p = obj(json!({"team": "02", "lead": false, "tag": "🦉 [Ops·Eng] Eve Moss", "name": "Eve Moss", "slug": "eve"}));
    for bad in ["evil.sh", "sub/PROFILE.md", "../x.md"] {
        let docs = obj(json!({ bad: "x" }));
        let e = write::node_create(&fx.ws, "person", p.clone(), docs, &opts(&c, "node_create")).unwrap_err();
        assert!(e.contains("not writable") || e.contains("not allowed"), "{bad}: {e}");
    }
    assert!(!fx.root().join("people/0005-eve").exists());
    let docs = obj(json!({"NOTES.md": "hi\n"}));
    write::node_create(&fx.ws, "person", p, docs, &opts(&c, "node_create")).unwrap();
    assert_eq!(fx.read("people/0005-eve/NOTES.md"), "hi\n");
}

#[test]
fn event_sourced_nodes_are_never_purged() {
    let fx = common::fixture();
    set_config(&fx, "[write]\nenabled = true\n", "[write]\nenabled = true\npurge = [\"person\"]\n");
    let c = common::hr();
    let e = write::node_delete(&fx.ws, "0003", None, "gone", true, &opts(&c, "node_delete")).unwrap_err();
    assert!(e.contains("event"), "{e}");
    assert!(fx.root().join("people/0003-cy/PROFILE.md").exists());
}

// ------------------------------------------------------------------ dormant state

#[test]
fn updating_a_dormant_node_keeps_it_dormant() {
    let fx = common::fixture();
    let c = common::hr();
    write::node_suspend(&fx.ws, "0003", None, "leave of absence", false, &opts(&c, "node_suspend")).unwrap();
    write::node_update(&fx.ws, "0003", None, obj(json!({"tag": "🐻 [Ops·Eng] Cy Young"})), Map::new(), &opts(&c, "node_update")).unwrap();
    let v = seogo::tools::get(&fx.ws, "0003", None, &[], &[]).unwrap();
    assert_eq!(v["fields"]["status"], "dormant", "{v}");
    assert_eq!(v["fields"]["tag"], "🐻 [Ops·Eng] Cy Young");
}

fn last_date(fx: &common::Fx) -> String {
    let t = fx.read("people.jsonl");
    let l = t.lines().last().unwrap();
    serde_json::from_str::<Value>(l).unwrap()["date"].as_str().unwrap().to_string()
}

#[test]
fn suspend_and_resume_carry_no_fields_and_dormant_cannot_be_reopened() {
    for (extra, why) in [
        (r#"{"date": "D", "op": "pause", "id": "0003", "team": "01"}"#, "must not change fields"),
        (
            r#"{"date": "D", "op": "pause", "id": "0003"}
{"date": "D", "op": "rehire", "id": "0003"}"#,
            "not allowed",
        ),
    ] {
        let fx = common::fixture();
        let d = last_date(&fx);
        fx.write("people.jsonl", &(fx.read("people.jsonl") + &extra.replace("\"D\"", &format!("\"{d}\"")) + "\n"));
        // the bad line is skipped and reported; the rest stays readable
        let e = fx.ws.snapshot().unwrap().graph.load_errors.join("; ");
        assert!(e.contains(why), "{extra}: {e}");
        let c = seogo::tools::check(&fx.ws).unwrap();
        assert!(c["errors"].to_string().contains(why), "{c}");
    }
}

// ------------------------------------------------------------------ cache and paths

#[test]
fn external_wiki_edits_are_seen() {
    let fx = common::fixture();
    let before = seogo::wiki::page_get(&fx.ws, "wiki/pages/beta").unwrap();
    assert!(!before["text"].as_str().unwrap().contains("edited outside"));
    std::thread::sleep(std::time::Duration::from_millis(20));
    fx.write("wiki/pages/beta.md", &(fx.read("wiki/pages/beta.md") + "\nedited outside\n"));
    let after = seogo::wiki::page_get(&fx.ws, "wiki/pages/beta").unwrap();
    assert!(after["text"].as_str().unwrap().contains("edited outside"), "{after}");
    fx.write("wiki/pages/zeta.md", "# Zeta\n");
    assert!(seogo::wiki::page_get(&fx.ws, "wiki/pages/zeta").is_ok());
}

#[test]
fn memory_path_cannot_escape_the_workspace() {
    let fx = common::fixture();
    set_config(&fx, "path = \"memories\"", "path = \"memories/../../outside\"");
    let e = fx.ws.memory().err().unwrap_or_default();
    assert!(e.contains("inside the workspace"), "{e}");
    assert!(!fx.dir.path().join("outside").exists());
}

#[test]
fn protected_paths_match_whole_segments_after_normalising() {
    let d = tempfile::tempdir().unwrap();
    let p = vec![".tool".to_string(), "a/b".to_string()];
    let g = |rel: &str| seogo::memory::guard_location(&d.path().join(rel), &p);
    assert!(g(".tool/mem").is_err());
    assert!(g(".tool_backup/mem").is_ok(), "a longer name is another folder");
    assert!(g("x/a/b/mem").is_err());
    assert!(g("x/a/c/../b/mem").is_err(), ".. is resolved first");
    assert!(g(".tool/../other/mem").is_ok());
}

// ------------------------------------------------------------------ event fields

/// Fields must not override the op, the target id, the date, the status or the folder.
#[test]
fn fields_cannot_override_op_id_date_or_status() {
    let fx = common::fixture();
    let c = common::hr();
    let before = fx.read("people.jsonl");
    for (k, v) in [
        ("op", json!("leave")),
        ("id", json!("0001")),
        ("date", json!("2020-01-01")),
        ("status", json!("active")),
        ("folder", json!("../x")),
        ("_path", json!("x")),
        ("bad key", json!("x")),
    ] {
        let mut f = Map::new();
        f.insert(k.to_string(), v);
        let e = write::node_update(&fx.ws, "0003", None, f, Map::new(), &opts(&c, "node_update")).unwrap_err();
        assert!(e.contains(k) || e.contains("field name"), "{k}: {e}");
    }
    // the same keys on create
    let p = obj(json!({"team": "02", "lead": false, "tag": "🦉 [Ops·Eng] Eve Moss", "name": "Eve Moss", "slug": "eve", "op": "leave"}));
    assert!(write::node_create(&fx.ws, "person", p, Map::new(), &opts(&c, "node_create")).is_err());
    assert_eq!(fx.read("people.jsonl"), before, "nothing written");
}

/// Values are one-line scalars; a configured schema limits names, types and values.
#[test]
fn field_values_follow_the_schema() {
    let fx = common::fixture();
    let c = common::hr();
    let up = |f: Value| write::node_update(&fx.ws, "0003", None, obj(f), Map::new(), &opts(&c, "node_update"));
    assert!(up(json!({"name": "a\nb"})).unwrap_err().contains("one line"));
    assert!(up(json!({"name": "a | b"})).unwrap_err().contains("one line"));
    assert!(up(json!({"name": {"x": 1}})).unwrap_err().contains("string, number"));
    assert!(up(json!({"name": "x".repeat(501)})).unwrap_err().contains("longer"));
    set_config(
        &fx,
        "required = [\"team\", \"lead\", \"tag\", \"name\", \"slug\"]\n",
        "required = [\"team\", \"lead\", \"tag\", \"name\", \"slug\"]\nfields = { team = { values = [\"01\", \"02\"] }, lead = { type = \"bool\" }, tag = {}, name = { max_len = 40 } }\n",
    );
    assert!(up(json!({"nickname": "x"})).unwrap_err().contains("not writable"));
    assert!(up(json!({"team": "09"})).unwrap_err().contains("one of"));
    assert!(up(json!({"lead": "yes"})).unwrap_err().contains("bool"));
    up(json!({"name": "Cy Young Jr", "reason": "renamed"})).unwrap();
    let v = seogo::tools::get(&fx.ws, "0003", None, &[], &[]).unwrap();
    assert_eq!(v["fields"]["name"], "Cy Young Jr", "{v}");
}

/// A field with `list`: each item follows the schema, and the graph follows each item.
#[test]
fn a_list_field_is_checked_item_by_item() {
    let fx = common::fixture();
    let c = common::hr();
    let up = |f: Value| write::node_update(&fx.ws, "0003", None, obj(f), Map::new(), &opts(&c, "node_update"));
    // without a schema that asks for one a list is refused as before
    assert!(up(json!({"rooms": ["01"]})).unwrap_err().contains("string, number"));
    let required = "required = [\"team\", \"lead\", \"tag\", \"name\", \"slug\"]\n";
    let fields = "fields = { team = {}, name = {}, rooms = { list = true, pattern = '^\\d\\d$' } }\n";
    set_config(&fx, required, &format!("{required}{fields}"));
    set_config(&fx, "[[bundles]]", "[[relations]]\nkind = \"field\"\nname = \"visits\"\nfrom = \"person\"\nto = \"room\"\nfield = \"rooms\"\n\n[[bundles]]");
    for (bad, why) in [
        (json!("01"), "must be a list"),
        (json!(["01", "x"]), "(item 2 of the list)"),
        (json!(["01", "01"]), "twice"),
        (json!(["01", null]), "null"),
        (json!(["01", " "]), "item 2 of the list is empty"),
        (json!([["01"]]), "string, number"),
        (json!([1]), "string"),
    ] {
        let e = up(json!({"rooms": bad})).unwrap_err();
        assert!(e.contains(why), "{bad}: {e}");
    }
    assert!(up(json!({"name": ["a"]})).unwrap_err().contains("string, number"));
    let visits = || {
        let v = seogo::tools::related(&fx.ws, "0003", None, Some("visits"), 1).unwrap();
        ["01", "02"].map(|id| v.to_string().contains(&format!("\"id\":\"{id}\"")))
    };
    up(json!({"rooms": ["01", "02"]})).unwrap();
    let v = seogo::tools::get(&fx.ws, "0003", None, &[], &[]).unwrap();
    assert_eq!(v["fields"]["rooms"], json!(["01", "02"]), "{v}");
    assert_eq!(visits(), [true, true]);
    // the same list again writes nothing; another one replaces it
    assert_eq!(up(json!({"rooms": ["01", "02"]})).unwrap()["changed"], json!([]));
    // the answer says what goes, before it is written and after
    let dry = write::Opts { dry_run: true, ..opts(&c, "node_update") };
    let r = write::node_update(&fx.ws, "0003", None, obj(json!({"rooms": ["02", "03"]})), Map::new(), &dry).unwrap();
    let want = json!({"rooms": {"added": ["03"], "removed": ["01"], "before": ["01", "02"]}});
    assert_eq!(r["lists"], want, "{r}");
    let r = up(json!({"rooms": ["02"], "name": "Cy"})).unwrap();
    assert_eq!(r["lists"]["rooms"]["removed"], json!(["01"]), "{r}");
    assert!(up(json!({"name": "Cy Young"})).unwrap().get("lists").is_none());
    let v = seogo::tools::list_types(&fx.ws).unwrap();
    let person = v["types"].as_array().unwrap().iter().find(|t| t["name"] == "person").unwrap();
    assert_eq!(person["lists"], json!(["rooms"]), "{person}");
    assert_eq!(visits(), [false, true]);
    // null takes all of them away, and says so too
    let gone = json!({"rooms": {"added": [], "removed": ["02"], "before": ["02"]}});
    let dry = write::Opts { dry_run: true, ..opts(&c, "node_update") };
    let r = write::node_update(&fx.ws, "0003", None, obj(json!({"rooms": null})), Map::new(), &dry).unwrap();
    assert_eq!(r["lists"], gone, "{r}");
    let r = up(json!({"rooms": null})).unwrap();
    assert_eq!(r["lists"], gone, "{r}");
    assert_eq!(visits(), [false, false]);
    assert!(up(json!({"rooms": []})).unwrap().get("lists").is_none(), "nothing was there");
    // no list, no `lists`
    assert!(up(json!({"name": null})).unwrap().get("lists").is_none());
    up(json!({"name": "Cy Young", "rooms": ["02"]})).unwrap();
    up(json!({"rooms": []})).unwrap();
    assert_eq!(visits(), [false, false]);
    // a list has no place in the name of a folder
    set_config(&fx, "folder = \"{id}-{slug}\"", "folder = \"{id}-{rooms}\"");
    assert!(up(json!({"name": "X"})).unwrap_err().contains("folder"));
}

/// Items with commas and quotes, a log with CRLF, a field that held one name, and a secret in one item.
#[test]
fn list_items_are_kept_as_they_are() {
    let fx = common::fixture();
    let c = common::hr();
    let required = "required = [\"team\", \"lead\", \"tag\", \"name\", \"slug\"]\n";
    set_config(&fx, required, &format!("{required}fields = {{ likes = {{ list = true }} }}\n"));
    set_config(&fx, "secret_patterns = [", "secret_patterns = ['^hidden$', ");
    let old = "{\"date\": \"2026-01-03\", \"op\": \"change\", \"id\": \"0003\", \"likes\": \"tea\"}\n";
    fx.write("people.jsonl", &(fx.read("people.jsonl") + old).replace("\r\n", "\n").replace('\n', "\r\n"));
    let up = |likes: Value| write::node_update(&fx.ws, "0003", None, obj(json!({"likes": likes})), Map::new(), &opts(&c, "node_update"));
    assert!(up(json!(["tea", "hidden"])).unwrap_err().contains("secret"));
    let likes = json!(["tea", "salt, pepper", "the \"good\" kind"]);
    let r = up(likes.clone()).unwrap();
    assert_eq!(r["lists"]["likes"]["removed"], json!([]), "one name counts as a list of one: {r}");
    let text = fx.read("people.jsonl");
    assert!(text.ends_with("\r\n") && !text.replace("\r\n", "").contains('\n'), "{text:?}");
    let v = seogo::tools::get(&fx.ws, "0003", None, &[], &[]).unwrap();
    assert_eq!(v["fields"]["likes"], likes, "{v}");
}

// ------------------------------------------------------------------ protected paths and hashing

#[test]
fn protected_paths_are_never_written() {
    for (rel, hit) in [
        (".git/config", true),
        ("a/.GIT/hooks/x", true),
        (".seogo/setup.toml", true),
        (".Seogo/local/txn", true),
        ("seogo.toml", true),
        ("docs/seogo.toml", false),
        (".seogoish/x", false),
        ("people/x.md", false),
    ] {
        assert_eq!(txn::protected(rel, &[]).is_some(), hit, "{rel}");
    }
    let dir = tempfile::tempdir().unwrap();
    let mut plan = Plan::default();
    assert!(plan.put(dir.path(), ".git/hooks/pre-commit", Some(b"x".to_vec())).unwrap_err().contains("protected"));
    // configured extra paths and the config file itself, through a write tool
    let fx = common::fixture();
    let c = common::hr();
    set_config(&fx, "[write]\nenabled = true\n", "[write]\nenabled = true\nprotected = [\"people/0001-ada\"]\n");
    let e = write::node_update(&fx.ws, "0001", None, Map::new(), obj(json!({"NOTES.md": "x"})), &opts(&c, "node_update")).unwrap_err();
    assert!(e.contains("protected"), "{e}");
    write::node_update(&fx.ws, "0002", None, Map::new(), obj(json!({"NOTES.md": "x"})), &opts(&c, "node_update")).unwrap();
}

fn link_args(path: &str) -> write::RegisterArgs<'_> {
    write::RegisterArgs { owner: "0003", kind: "avatar", path: Some(path), source: None, description: "" }
}

#[test]
fn registered_files_respect_protected_paths_and_copies_the_size_limit() {
    let fx = common::fixture();
    let c = common::hr();
    fx.write(".seogo/local/secret.txt", "x");
    for p in [".seogo/local/secret.txt", "seogo.toml", ".git/config"] {
        let e = write::resource_register(&fx.ws, &link_args(p), &opts(&c, "resource_register")).unwrap_err();
        assert!(e.contains("protected"), "{p}: {e}");
    }
    set_config(&fx, "registry = \"resources.jsonl\"\n", "registry = \"resources.jsonl\"\nmax_bytes = 1000\n");
    fx.write("people/0003-cy/big.bin", &"x".repeat(1001));
    let copy = write::RegisterArgs { kind: "file", path: None, source: Some("people/0003-cy/big.bin"), ..link_args("") };
    let e = write::resource_register(&fx.ws, &copy, &opts(&c, "resource_register")).unwrap_err();
    assert!(e.contains("1001 bytes, over [resources] max_bytes = 1000"), "{e}");
    write::resource_register(&fx.ws, &link_args("people/0003-cy/big.bin"), &opts(&c, "resource_register")).unwrap();
    fx.write("people/0003-cy/face.webp", &"y".repeat(900));
    let r = write::resource_register(&fx.ws, &link_args("people/0003-cy/face.webp"), &opts(&c, "resource_register")).unwrap();
    let id = r["id"].as_str().unwrap().to_string();
    let v = write::resource_get(&fx.ws, &id).unwrap();
    assert_eq!(v["hash_ok"], true, "{v}");
    assert_eq!(v["bytes"], 900);
    // the limit is not about files that lie here: another one is seen at any size
    fx.write("people/0003-cy/face.webp", &"y".repeat(2000));
    let v = write::resource_get(&fx.ws, &id).unwrap();
    assert_eq!(v["hash_ok"], false, "{v}");
}

// ------------------------------------------------------------------ journal and recovery

/// A crash in the middle of a transaction (here: a panic during verify) is
/// rolled back by the next write from the journal.
#[test]
fn crashed_transaction_is_rolled_back_from_the_journal() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(root.join("a.md"), "old a\n").unwrap();
    std::fs::write(root.join("gone.md"), "keep me\n").unwrap();
    let mut plan = Plan::default();
    plan.put(root, "a.md", Some(b"new a\n".to_vec())).unwrap();
    plan.put(root, "sub/dir/b.md", Some(b"new b\n".to_vec())).unwrap();
    plan.put(root, "gone.md", None).unwrap();
    let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| plan.apply(&ctx(root), || panic!("power cut"))));
    assert!(crash.is_err());
    // the crash left the new contents and a committing journal
    assert_eq!(std::fs::read_to_string(root.join("a.md")).unwrap(), "new a\n");
    assert!(!root.join("gone.md").exists());
    assert_eq!(txn::leftovers(root).len(), 1);
    // the next write recovers first
    let mut next = Plan::default();
    next.put(root, "c.md", Some(b"c\n".to_vec())).unwrap();
    next.apply(&ctx(root), || Ok(())).unwrap();
    assert_eq!(std::fs::read_to_string(root.join("a.md")).unwrap(), "old a\n");
    assert_eq!(std::fs::read_to_string(root.join("gone.md")).unwrap(), "keep me\n");
    assert!(!root.join("sub").exists(), "new folders removed");
    assert!(txn::leftovers(root).is_empty());
    let log = std::fs::read_to_string(root.join(".seogo/audit.jsonl")).unwrap();
    assert!(log.lines().any(|l| l.contains("\"recovered\":true")), "{log}");
    // no staged temp files are left anywhere
    let stray: Vec<_> = walk(root).into_iter().filter(|p| p.contains(".seogo-tmp-")).collect();
    assert!(stray.is_empty(), "{stray:?}");
}

/// A new file someone changed after the crash is not deleted by recovery.
#[test]
fn recovery_keeps_files_changed_after_the_crash() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut plan = Plan::default();
    plan.put(root, "n.md", Some(b"seogo\n".to_vec())).unwrap();
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| plan.apply(&ctx(root), || panic!("crash"))));
    std::fs::write(root.join("n.md"), "a person typed this\n").unwrap();
    let r = txn::recover(root, ".seogo/audit.jsonl", &[]).unwrap_err();
    assert!(r.contains("rollback incomplete"), "{r}");
    assert_eq!(std::fs::read_to_string(root.join("n.md")).unwrap(), "a person typed this\n");
    assert_eq!(txn::leftovers(root).len(), 1, "left for a person");
    // a failed rollback blocks later writes until a person removes it
    let mut next = Plan::default();
    next.put(root, "m.md", Some(b"m\n".to_vec())).unwrap();
    assert!(next.apply(&ctx(root), || Ok(())).is_err());
    assert!(!root.join("m.md").exists());
    assert_eq!(std::fs::read_to_string(root.join("n.md")).unwrap(), "a person typed this\n");
}

/// An existing file a person edited after the crash is not overwritten by
/// the backup either: recovery leaves it and keeps the journal.
#[test]
fn recovery_keeps_edits_of_existing_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(root.join("e.md"), "old\n").unwrap();
    let mut plan = Plan::default();
    plan.put(root, "e.md", Some(b"seogo\n".to_vec())).unwrap();
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| plan.apply(&ctx(root), || panic!("crash"))));
    std::fs::write(root.join("e.md"), "a person typed this\n").unwrap();
    let r = txn::recover(root, ".seogo/audit.jsonl", &[]).unwrap_err();
    assert!(r.contains("rollback incomplete"), "{r}");
    assert_eq!(std::fs::read_to_string(root.join("e.md")).unwrap(), "a person typed this\n");
    assert_eq!(txn::leftovers(root).len(), 1, "left for a person");
}

/// Waiting for the write lock has a limit and names the lock file.
#[test]
fn lock_wait_times_out_with_the_path() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("x.lock");
    let _held = txn::lock_file(&p, std::time::Duration::from_secs(1)).unwrap();
    // a second handle in the same process conflicts like another process would
    let e = txn::lock_file(&p, std::time::Duration::from_millis(100)).unwrap_err().text;
    assert!(e.contains("timed out") && e.contains("x.lock"), "{e}");
}

fn walk(root: &std::path::Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.push(p.to_string_lossy().to_string());
            }
        }
    }
    out
}

// ------------------------------------------------------------------ write targets

/// Writes need an exact id or alias; a partial name is refused with candidates,
/// and the result names the resolved target. Reads still accept partial names.
#[test]
fn writes_resolve_only_exact_ids_and_aliases() {
    let fx = common::fixture();
    let c = common::hr();
    let before = fx.read("people.jsonl");
    let e = write::node_update(&fx.ws, "Cy", None, obj(json!({"name": "Cy Young Jr"})), Map::new(), &opts(&c, "node_update")).unwrap_err();
    assert!(e.contains("exact id or alias") && e.contains("Did you mean") && e.contains("0003"), "{e}");
    let e = seogo::tools::memory_add(&fx.ws, seogo::tools::NewMemory { owner: "Young", text: "x", source: "t", ..Default::default() }).unwrap_err();
    assert!(e.contains("Did you mean"), "{e}");
    assert_eq!(fx.read("people.jsonl"), before);
    // reads keep partial matching
    assert_eq!(seogo::tools::get(&fx.ws, "Cy", None, &[], &[]).unwrap()["id"], "0003");
    // exact alias works and the target is returned
    let r = write::node_update(&fx.ws, "Cy Young", None, obj(json!({"name": "Cy Young Jr"})), Map::new(), &opts(&c, "node_update")).unwrap();
    assert_eq!(r["target"]["id"], "0003", "{r}");
    assert_eq!(r["target"]["type"], "person");
    let r = seogo::tools::memory_add(&fx.ws, seogo::tools::NewMemory { owner: "0002", text: "Likes tea.", source: "t", ..Default::default() }).unwrap();
    assert_eq!(r["target"]["id"], "0002", "{r}");
}

// ------------------------------------------------------------------ human approval

/// An approval is used once, is bound to its operation, and "code" mode keeps
/// the old resend-the-code behaviour for setups without a terminal.
#[test]
fn approvals_are_one_time_and_bound_to_the_operation() {
    let fx = common::fixture();
    let c = common::hr();
    let o = |dry_run, confirm| write::Opts { caller: &c, tool: "node_delete", dry_run, confirm, date: None };
    let dry = write::node_delete(&fx.ws, "0003", None, "x", false, &o(true, None)).unwrap();
    let code = dry["confirm"].as_str().unwrap().to_string();
    assert_eq!(seogo::approval::list(fx.root()).len(), 1);
    assert!(seogo::approval::take(fx.root(), &code, "node_update:replace").unwrap_err().contains("not node_update:replace"));
    assert!(seogo::approval::approve(fx.root(), "../x").is_err(), "codes are hex only");
    seogo::approval::approve(fx.root(), &code).unwrap();
    seogo::approval::take(fx.root(), &code, "node_end").unwrap();
    assert!(seogo::approval::take(fx.root(), &code, "node_end").unwrap_err().contains("no pending approval"), "used once");
    // code mode: resending the code is enough
    set_config(&fx, "confirm = [", "approval = \"code\"\nconfirm = [");
    let v = write::node_delete(&fx.ws, "0002", None, "x", false, &o(false, None)).unwrap();
    let code = v["confirm"].as_str().unwrap().to_string();
    let v = write::node_delete(&fx.ws, "0002", None, "x", false, &o(false, Some(&code))).unwrap();
    assert_eq!(v["ok"], true, "{v}");
}

// ------------------------------------------------------------------ approval codes and related checks

/// With `recorded` and `event_id` in the event log (new on every call) the
/// approved dry run and the real call still get the same code, in both
/// approval modes; a change to the file in between makes a new code.
#[test]
fn approval_codes_ignore_record_times_and_event_ids() {
    let fx = common::fixture();
    set_config(&fx, "ended_value = \"left\"", "ended_value = \"left\"\nrecorded = \"recorded\"\nevent_id = \"event_id\"");
    fx.ws.invalidate();
    let c = common::hr();
    let o = |dry_run, confirm| write::Opts { caller: &c, tool: "node_end", dry_run, confirm, date: None };
    let dry = write::node_delete(&fx.ws, "0003", None, "leaving", false, &o(true, None)).unwrap();
    let code = dry["confirm"].as_str().unwrap().to_string();
    std::thread::sleep(std::time::Duration::from_millis(30));
    let again = write::node_delete(&fx.ws, "0003", None, "leaving", false, &o(true, None)).unwrap();
    assert_eq!(again["confirm"], dry["confirm"], "same change, same code");
    seogo::approval::approve(fx.root(), &code).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(30));
    let done = write::node_delete(&fx.ws, "0003", None, "leaving", false, &o(false, Some(&code))).unwrap();
    assert_eq!(done["ok"], true, "{done}");
    let last = fx.read("people.jsonl").lines().last().unwrap().to_string();
    assert!(last.contains("\"recorded\"") && last.contains("\"event_id\""), "{last}");
    // code mode
    set_config(&fx, "confirm = [", "approval = \"code\"\nconfirm = [");
    fx.ws.invalidate();
    let v = write::node_delete(&fx.ws, "0002", None, "x", false, &o(false, None)).unwrap();
    let code = v["confirm"].as_str().unwrap().to_string();
    std::thread::sleep(std::time::Duration::from_millis(30));
    // someone else changes the file in between: the old code no longer fits
    let mut people = fx.read("people.jsonl");
    people.push_str("{\"date\": \"2026-01-01\", \"op\": \"change\", \"id\": \"0001\", \"name\": \"Ada L\"}\n");
    fx.write("people.jsonl", &people);
    fx.ws.invalidate();
    let v = write::node_delete(&fx.ws, "0002", None, "x", false, &o(false, Some(&code))).unwrap();
    assert!(v.get("confirmation_required").is_some(), "{v}");
    let code = v["confirm"].as_str().unwrap().to_string();
    std::thread::sleep(std::time::Duration::from_millis(30));
    let v = write::node_delete(&fx.ws, "0002", None, "x", false, &o(false, Some(&code))).unwrap();
    assert_eq!(v["ok"], true, "{v}");
}

/// Purging a copied resource (gated) works after approval although the
/// registry line carries a new record time on every call.
#[test]
fn approved_resource_purge_runs() {
    let fx = common::fixture();
    set_config(&fx, "confirm = [", "confirm = [\"resource_delete:purge\", ");
    fx.ws.invalidate();
    let c = common::hr();
    fx.write("inbox/report.txt", "hello");
    let r = write::resource_register(&fx.ws, &copy_args("inbox/report.txt"), &opts(&c, "resource_register")).unwrap();
    let id = r["id"].as_str().unwrap().to_string();
    let o = |dry_run, confirm| write::Opts { caller: &c, tool: "resource_delete", dry_run, confirm, date: None };
    let dry = write::resource_delete(&fx.ws, &id, "duplicate", true, &o(true, None)).unwrap();
    let code = dry["confirm"].as_str().unwrap().to_string();
    seogo::approval::approve(fx.root(), &code).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(30));
    let v = write::resource_delete(&fx.ws, &id, "duplicate", true, &o(false, Some(&code))).unwrap();
    assert_eq!(v["ok"], true, "{v}");
    assert!(!fx.root().join("people/0003-cy/files/report.txt").exists());
}

/// Gate names are checked when the config loads: the current tool names
/// work, the old names still work (check warns), anything else is an error;
/// so is an unknown approval mode, group or role, and a bundle wrap loop
///.
#[test]
fn permission_settings_are_validated() {
    let fx = common::fixture();
    let c = common::hr();
    let base = fx.read("seogo.toml");
    let load = |text: &str| {
        fx.write("seogo.toml", text);
        seogo::store::Workspace::open(fx.root(), None).map(|_| ())
    };
    let gated = |text: &str| base.replace("confirm = [\"node_update:replace\", \"node_end\"]", text);
    // the new tool name gates node_end
    load(&gated("confirm = [\"node_end\"]")).unwrap();
    fx.ws.invalidate();
    let v = write::node_delete(&fx.ws, "0003", None, "x", false, &opts(&c, "node_end")).unwrap();
    assert!(v.get("confirmation_required").is_some(), "{v}");
    // the old name too, with a warning from check
    load(&gated("confirm = [\"node_delete\"]")).unwrap();
    fx.ws.invalidate();
    let v = write::node_delete(&fx.ws, "0003", None, "x", false, &opts(&c, "node_end")).unwrap();
    assert!(v.get("confirmation_required").is_some(), "{v}");
    let chk = seogo::tools::check(&fx.ws).unwrap();
    assert!(chk["warnings"].to_string().contains("old name of"), "{chk}");
    for (text, want) in [
        (gated("confirm = [\"node_ended\"]"), "unknown operation"),
        (gated("confirm = []\napproval = \"chat\""), "approval must be"),
        (base.replace("groups = [\"read\", \"memory\"]", "groups = [\"read\", \"memories\"]"), "unknown group"),
        (base.replace("default_role = \"member\"", "default_role = \"members\""), "no role named"),
        (base.replace("room = \"HR\"\nrole = \"hr\"", "room = \"HR\"\nrole = \"hrr\""), "no role named"),
        (base.replace("secret_patterns = [", "secret_patterns = ['(unclosed', "), "secret_patterns"),
    ] {
        let e = load(&text).unwrap_err();
        assert!(e.contains(want), "{want}: {e}");
    }
}

/// A bundle that wraps itself through other bundles is refused when the
/// config loads instead of overflowing the stack later.
#[test]
fn bundle_wrap_loops_are_refused() {
    let fx = common::fixture();
    let cfg = fx.read("seogo.toml");
    let extra = "\n[[bundles]]\nname = \"a\"\ntarget = \"room\"\nwrap = \"b\"\n[[bundles.cases]]\nfooter = \"a\"\n\n[[bundles]]\nname = \"b\"\ntarget = \"room\"\nwrap = \"a\"\n[[bundles.cases]]\nfooter = \"b\"\n";
    let (head, tail) = cfg.split_at(cfg.find("[[bundles]]").unwrap());
    fx.write("seogo.toml", &format!("{head}{extra}\n{tail}"));
    let e = seogo::store::Workspace::open(fx.root(), None).map(|_| ()).unwrap_err();
    assert!(e.contains("wrap loop"), "{e}");
    let e = seogo::bundle::check_wrap(&[]).map(|_| "ok").unwrap();
    assert_eq!(e, "ok");
}

/// Copy sources inside the workspace are never taken from protected paths,
/// whether named relatively or absolutely; a config file given with
/// --config inside the workspace is protected too; Windows device names and
/// names ending in a dot or space are refused.
#[test]
fn copies_never_read_protected_paths_and_custom_configs_are_protected() {
    let fx = common::fixture();
    let c = common::hr();
    fx.write(".git/config", "[remote \"origin\"]\n\turl = https://user:secret@example.com/x.git\n");
    fx.write(".seogo/local/approvals/x.json", "{}");
    for src in [
        ".git/config".to_string(),
        ".seogo/local/approvals/x.json".into(),
        "seogo.toml".into(),
        fx.root().join(".git").join("config").to_string_lossy().to_string(),
    ] {
        let e = write::resource_register(&fx.ws, &copy_args(&src), &opts(&c, "resource_register")).unwrap_err();
        assert!(e.contains("protected"), "{src}: {e}");
    }
    assert!(!fx.root().join("people/0003-cy/files").exists());
    // --config custom.toml inside the workspace, named through a different spelling
    std::fs::copy(fx.root().join("seogo.toml"), fx.root().join("custom.toml")).unwrap();
    let odd = fx.root().join("people").join("..").join("custom.toml");
    let ws = seogo::store::Workspace::open(fx.root(), Some(&odd)).unwrap();
    let e = write::resource_register(&ws, &link_args("custom.toml"), &opts(&c, "resource_register")).unwrap_err();
    assert!(e.contains("protected"), "{e}");
    // names every OS can handle
    for bad in ["notes/CON.md", "notes/nul", "notes/com1.txt", "notes/x.", "notes/x "] {
        assert!(seogo::txn::safe_path(fx.root(), bad).is_err(), "{bad}");
    }
    for ok in ["notes/console.md", "notes/com0.txt", "notes/comma.md", "notes/.hidden"] {
        assert!(seogo::txn::safe_path(fx.root(), ok).is_ok(), "{ok}");
    }
}

/// A new file gets no name that a colleague with Windows cannot check out. What is there already
/// is left alone.
#[test]
fn a_new_file_has_a_name_for_every_system() {
    let fx = common::fixture();
    let c = common::hr();
    let o = seogo::wiki::WriteOpts { caller: &c, dry_run: false, confirm: None };
    let page = |title: &str, dir: &str| {
        let p = seogo::wiki::NewPage { title, body: "x", slug: Some(title), dir: Some(dir), ..Default::default() };
        seogo::wiki::page_create_with(&fx.ws, &p, &o)
    };
    for (title, dir) in [("why?", "a"), ("a", "a\"b"), ("com\u{b9}", "a"), ("a|b", "a")] {
        let e = page(title, dir).unwrap_err();
        assert!(e.contains("Windows cannot have"), "{title} {dir}: {e}");
    }
    page("a", "what").unwrap();
    #[cfg(unix)]
    {
        fx.write("wiki/pages/say \"hi\"/old?.md", "# Old\n");
        page("new", "say \"hi\"").unwrap();
        let old = seogo::wiki::page_update(&fx.ws, "wiki/pages/say \"hi\"/old?.md", "# Old\n\nstill here\n", &o);
        assert!(old.is_ok(), "{old:?}");
        // it may go elsewhere under its name, but get no other one that is as bad
        let to = |key: &str, slug: Option<&str>, dir: &str| {
            seogo::wiki::page_move(&fx.ws, key, &seogo::wiki::PageMove { slug, dir: Some(dir), ..Default::default() }, &o)
        };
        assert!(to("wiki/pages/say \"hi\"/old?.md", Some("new?"), "kept").unwrap_err().contains("Windows cannot have"));
        to("wiki/pages/say \"hi\"/old?.md", None, "kept").unwrap();
        to("wiki/pages/what/a.md", None, "say \"hi\"").unwrap();
        assert!(["kept/old?.md", "say \"hi\"/a.md"].iter().all(|p| fx.root().join("wiki/pages").join(p).is_file()));
    }
}

/// Windows 8.3 short names (`GIT~1`, `SEOGO~1.TOM`) and names with
/// characters some file systems ignore (`.g\u{200c}it`) can name a
/// protected path under another spelling. They are refused everywhere a
/// tool takes a path.
#[test]
fn short_names_and_ignorable_characters_never_reach_protected_paths() {
    let fx = common::fixture();
    let c = common::hr();
    fx.write(".git/config", "[remote \"origin\"]\n\turl = https://user:secret@example.com/x.git\n");
    fx.write(".seogo/local/approvals/x.json", "{}");
    let short_exists = fx.root().join("GIT~1").join("config").is_file();
    eprintln!("8.3 short names on this volume: {short_exists}");
    for src in ["GIT~1/config", "SEOGO~1.TOM", "SEOGO~1/local/approvals/x.json", "people/../GIT~1/config", ".g\u{200c}it/config"] {
        let e = write::resource_register(&fx.ws, &copy_args(src), &opts(&c, "resource_register")).unwrap_err();
        assert!(e.contains("protected") || e.contains("short name") || e.contains("not allowed") || e.contains("invisible"), "{src}: {e}");
        let mut o = opts(&c, "resource_register");
        o.dry_run = true;
        assert!(write::resource_register(&fx.ws, &copy_args(src), &o).is_err(), "dry run {src}");
        let e = write::resource_register(&fx.ws, &link_args(src), &opts(&c, "resource_register")).unwrap_err();
        assert!(e.contains("protected") || e.contains("short name") || e.contains("not allowed") || e.contains("invisible"), "{src}: {e}");
    }
    assert!(!fx.root().join("people/0003-cy/files").exists());
    for rel in ["GIT~1/config", "a/SEOGO~2/x", "SEOGO~1.TOM", "docs/a\u{200b}b.md", "x\u{feff}"] {
        assert!(txn::protected(rel, &[]).is_some(), "{rel}");
        assert!(txn::safe_path(fx.root(), rel).is_err(), "{rel}");
    }
    for ok in ["notes/a~b.md", "notes/~draft.md", "notes/x~.md"] {
        assert!(txn::protected(ok, &[]).is_none(), "{ok}");
        assert!(txn::safe_path(fx.root(), ok).is_ok(), "{ok}");
    }
}

/// `seogo commit` rolls back a write a crash left half done before it
/// commits anything, so a half-applied transaction never reaches git
///.
#[test]
fn commit_recovers_crashed_transactions_first() {
    let fx = common::fixture();
    let root = fx.root().to_path_buf();
    let git = |args: &[&str]| {
        let o = std::process::Command::new("git").args(args).current_dir(&root).output().unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.name", "Test"]);
    git(&["config", "user.email", "test@example.com"]);
    git(&["config", "core.autocrlf", "false"]);
    fx.write(".gitignore", "/.seogo/local/\n");
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "init"]);
    let head = git(&["rev-parse", "HEAD"]);
    let before = fx.read("people/0001-ada/NOTES.md");
    // a two-file write that crashes after both renames, before the journal goes away
    let mut plan = Plan::default();
    plan.put(&root, "people/0001-ada/NOTES.md", Some(b"half done\n".to_vec())).unwrap();
    plan.put(&root, "people/0002-bora/NOTES.md", Some(b"half done too\n".to_vec())).unwrap();
    let ctx = Context { root: &root, audit_log: ".seogo/local/audit.jsonl", actor: "t", room: "HR", tool: "node_update", targets: vec![], protected: &[] };
    let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| plan.apply(&ctx, || panic!("power cut"))));
    assert!(crash.is_err());
    assert_eq!(fx.read("people/0001-ada/NOTES.md"), "half done\n");
    let r = write::commit(&fx.ws, false).unwrap();
    assert_eq!(r["ok"], true, "{r}");
    assert!(r["files"].as_array().unwrap().is_empty(), "nothing half done is committed: {r}");
    assert!(r["notes"].to_string().contains("recovered"), "{r}");
    assert_eq!(git(&["rev-parse", "HEAD"]), head);
    assert_eq!(fx.read("people/0001-ada/NOTES.md"), before);
    assert!(seogo::txn::leftovers(&root).is_empty());
}

/// person fields and documents are checked for secrets like memories,
/// and the built-in patterns cover common service tokens.
#[test]
fn person_writes_and_common_tokens_are_refused_as_secrets() {
    let fx = common::fixture();
    let c = common::hr();
    let tail = "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6";
    let samples = [
        format!("sk-{}-{tail}", "ant"),
        format!("xo{}-1234567890-abcdefghij", "xb"),
        format!("AI{}{}", "za", &format!("{tail}xyz")),
        format!("gl{}-{tail}", "pat"),
        format!("ey{}.ey{}.sig", "JhbGciOiJIUzI1NiJ9", "JzdWIiOiIxMjM0NTY3ODkwIn0"),
        format!("Authorization: {} {tail}", "Bearer"),
    ];
    for s in &samples {
        assert!(seogo::secrets::refuse_secrets(s, &Default::default()).is_err(), "{s}");
    }
    assert!(seogo::secrets::refuse_secrets("bearer of good news, eyes on the sky", &Default::default()).is_ok());
    let mut docs = serde_json::Map::new();
    docs.insert("NOTES.md".into(), json!(format!("key {}\n", samples[0])));
    let e = write::node_update(&fx.ws, "0002", None, serde_json::Map::new(), docs, &opts(&c, "node_update")).unwrap_err();
    assert!(e.contains("looks like a secret"), "{e}");
    // ordinary text that used to be refused
    for ok in [
        "See https://example.com/risk-management-best-practices-2026 for details",
        "the disk-usage-report-2026-12-18 file is ready",
        "task-force-alpha-kickoff-meeting notes",
        "Set password: use the vault",
        "order 1234 5678 9012 3456 shipped",
    ] {
        assert!(seogo::secrets::refuse_secrets(ok, &Default::default()).is_ok(), "{ok}");
    }
    for bad in ["password: hunter2hunter2", "card 4111 1111 1111 1111", &format!("AK{}", "IAABCDEFGHIJKLMNOP")] {
        let e = seogo::secrets::refuse_secrets(bad, &Default::default()).unwrap_err();
        assert!(e.contains("at character"), "{e}");
    }
    let off = seogo::config::Settings { secret_builtin: false, ..Default::default() };
    assert!(seogo::secrets::refuse_secrets(&samples[0], &off).is_ok());
    let custom = seogo::config::Settings { secret_builtin: false, secret_patterns: vec!["(?i)passcode".into()], ..Default::default() };
    assert!(seogo::secrets::refuse_secrets("Passcode 1", &custom).unwrap_err().contains("secret_patterns[0]"));
    let mut fields = serde_json::Map::new();
    fields.insert("note".into(), json!(samples[1]));
    let e = write::node_update(&fx.ws, "0002", None, fields, serde_json::Map::new(), &opts(&c, "node_update")).unwrap_err();
    assert!(e.contains("looks like a secret"), "{e}");
}

/// Re-review C: state files are replaced, never written through a hard
/// link, and a new temporary file never opens an existing one.
#[test]
fn state_files_are_replaced_not_written_through_links() {
    let d = tempfile::tempdir().unwrap();
    let outside = d.path().join("outside.txt");
    std::fs::write(&outside, "keep\n").unwrap();
    let state = d.path().join("state.json");
    std::fs::hard_link(&outside, &state).unwrap();
    seogo::util::replace_file(&state, b"{}").unwrap();
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep\n");
    assert_eq!(std::fs::read_to_string(&state).unwrap(), "{}");
    let e = seogo::util::write_new_file(&outside, b"x").unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep\n");
    let stray: Vec<_> = std::fs::read_dir(d.path()).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".tmp")).collect();
    assert!(stray.is_empty());
}

// ------------------------------------------------------------------ 0.1.1: review round 4

/// Make `link` a directory link (a junction on Windows) to `target`.
fn dir_link(target: &std::path::Path, link: &std::path::Path) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
    #[cfg(windows)]
    {
        std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(link).arg(target).output().is_ok_and(|o| o.status.success())
    }
}

/// Review 4, M1: a dry run of a gated operation does not write its pending
/// approval (with the preview of the change) through an approvals folder
/// that is a link or junction to a place outside the workspace.
#[test]
fn pending_approvals_are_not_written_through_a_linked_folder() {
    let fx = common::fixture();
    let sink = fx.dir.path().join("sink");
    std::fs::create_dir(&sink).unwrap();
    let local = fx.root().join(".seogo").join("local");
    std::fs::create_dir_all(&local).unwrap();
    if !dir_link(&sink, &local.join("approvals")) {
        eprintln!("directory links not permitted here; skipping");
        return;
    }
    let c = common::hr();
    let o = write::Opts { caller: &c, tool: "node_end", dry_run: true, confirm: None, date: None };
    let e = write::node_delete(&fx.ws, "0001", None, "test", false, &o).unwrap_err();
    assert!(e.contains("is a link"), "{e}");
    assert_eq!(std::fs::read_dir(&sink).unwrap().count(), 0, "no preview outside the workspace");
    assert!(seogo::approval::list(fx.root()).is_empty());
    assert!(seogo::approval::approve(fx.root(), "0123abcd").unwrap_err().contains("is a link"));
}

/// Review 4, M2: a write in a workspace with `[write] protected` does not
/// roll back a crashed journal that names a protected path; it stops and
/// keeps the backup.
#[test]
fn recovery_in_a_workspace_uses_its_protected_paths() {
    let fx = common::fixture();
    let rel = "people/0001-ada/NOTES.md";
    let before = fx.read(rel);
    // a write that crashes after its renames
    let mut plan = Plan::default();
    plan.put(fx.root(), rel, Some(b"crashed\n".to_vec())).unwrap();
    let cfg = fx.ws.config().unwrap();
    let c = Context { audit_log: &cfg.write.audit_log, ..ctx(fx.root()) };
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| plan.apply(&c, || panic!("power cut"))));
    assert!(r.is_err());
    // afterwards the folder becomes protected
    set_config(&fx, "[write]\nenabled = true", "[write]\nenabled = true\nprotected = [\"people/0001-ada\"]");
    fx.ws.invalidate();
    let hr = common::hr();
    let o = opts(&hr, "node_update");
    let docs = serde_json::json!({"NOTES.md": "other\n"}).as_object().unwrap().clone();
    let e = write::node_update(&fx.ws, "0003", None, serde_json::Map::new(), docs, &o).unwrap_err();
    assert!(e.contains("protected path people/0001-ada"), "{e}");
    assert_eq!(fx.read(rel), "crashed\n", "not restored over the protected path");
    let left = txn::leftovers(fx.root());
    assert_eq!(left.len(), 1);
    assert_eq!(std::fs::read_to_string(std::path::Path::new(&left[0]).join("0")).unwrap(), before, "backup kept");
    // `seogo check` says a person is needed
    let chk = seogo::tools::check(&fx.ws).unwrap();
    assert!(chk["warnings"].to_string().contains("until a person resolves it"), "{chk}");
}
