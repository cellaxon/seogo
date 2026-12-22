//! Persona (node) writes, resources, transactions and permissions.
mod common;
use seogo::perms::{self, Caller};
use seogo::txn::{Context, Plan};
use seogo::{tools, write};
use serde_json::{Map, Value, json};

fn obj(v: Value) -> Map<String, Value> {
    v.as_object().unwrap().clone()
}

fn opts<'a>(c: &'a Caller, tool: &'a str, dry: bool, confirm: Option<&'a str>) -> write::Opts<'a> {
    write::Opts { caller: c, tool, dry_run: dry, confirm, date: None }
}

fn new_person() -> Map<String, Value> {
    obj(json!({"team": "02", "lead": false, "tag": "🦉 [Ops·Eng] Eve Moss", "name": "Eve Moss", "slug": "eve"}))
}

#[test]
fn create_dry_run_writes_nothing() {
    let fx = common::fixture();
    let before = fx.read("people.jsonl");
    let c = common::hr();
    let v = write::node_create(&fx.ws, "person", new_person(), Map::new(), &opts(&c, "node_create", true, None)).unwrap();
    assert_eq!(v["dry_run"], true);
    assert_eq!(v["id"], "0005");
    let files: Vec<String> = v["files"].as_array().unwrap().iter().map(|f| f["path"].as_str().unwrap().to_string()).collect();
    assert!(files.contains(&"people.jsonl".to_string()) && files.contains(&"people/0005-eve/PROFILE.md".to_string()), "{files:?}");
    assert_eq!(fx.read("people.jsonl"), before);
    assert!(!fx.root().join("people/0005-eve").exists());
}

#[test]
fn create_appends_event_and_folder_and_audit() {
    let fx = common::fixture();
    let c = common::hr();
    let v = write::node_create(&fx.ws, "person", new_person(), Map::new(), &opts(&c, "node_create", false, None)).unwrap();
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["notice"], "regenerate the index");
    let last = fx.read("people.jsonl").lines().last().unwrap().to_string();
    // Python json.dumps(ensure_ascii=False) layout, folder rendered from the template
    assert!(last.starts_with("{\"date\": \""), "{last}");
    assert!(last.contains("\"op\": \"hire\", \"id\": \"0005\", \"folder\": \"0005-eve\", \"team\": \"02\""), "{last}");
    assert!(last.contains("\"folder\": \"0005-eve\"") && last.contains("Eve Moss") && !last.contains("slug"), "{last}");
    let profile = fx.read("people/0005-eve/PROFILE.md");
    assert!(profile.starts_with("# Eve Moss\n\n- Emoji: 🦉"), "{profile}");
    let audit = fx.read(".seogo/local/audit.jsonl");
    assert!(audit.contains("\"tool\":\"node_create\"") && audit.contains("\"actor\":\"tester\"") && audit.contains("\"before\""));
    let p = tools::get(&fx.ws, "Eve Moss", None, &[], &[]).unwrap();
    assert_eq!(p["fields"]["status"], "active");
    // the new person joins the Ops room bundle
    // (room file not updated yet, so the consistency check asks to regenerate)
    let e = tools::bundle(&fx.ws, "room", "Ops", &[], &[]).unwrap_err();
    assert!(e.contains("regenerate"));
}

#[test]
fn create_refuses_existing_id_and_bad_slug() {
    let fx = common::fixture();
    let c = common::hr();
    let mut f = new_person();
    f.insert("id".into(), json!("0004"));
    assert!(write::node_create(&fx.ws, "person", f, Map::new(), &opts(&c, "node_create", false, None)).unwrap_err().contains("never reused"));
    let mut f = new_person();
    f.insert("slug".into(), json!("../x"));
    assert!(write::node_create(&fx.ws, "person", f, Map::new(), &opts(&c, "node_create", false, None)).is_err());
}

#[test]
fn update_fields_and_docs() {
    let fx = common::fixture();
    let c = common::hr();
    let docs = obj(json!({"NOTES.md": "# Notes\n\nNow likes coffee.\n"}));
    let v = write::node_update(&fx.ws, "Ada Lovelace", None, obj(json!({"name": "Ada King"})), docs, &opts(&c, "node_update", false, None)).unwrap();
    assert_eq!(v["ok"], true, "{v}");
    assert!(fx.read("people.jsonl").lines().last().unwrap().contains("\"op\": \"change\", \"id\": \"0001\", \"name\": \"Ada King\""));
    assert_eq!(fx.read("people/0001-ada/NOTES.md"), "# Notes\n\nNow likes coffee.\n");
    // unchanged values produce no event
    let n = fx.read("people.jsonl").lines().count();
    let v = write::node_update(&fx.ws, "0001", None, obj(json!({"name": "Ada King"})), Map::new(), &opts(&c, "node_update", false, None)).unwrap();
    assert_eq!(v["changed"], json!([]));
    assert_eq!(fx.read("people.jsonl").lines().count(), n);
}

#[test]
fn doc_outside_allow_list_is_refused() {
    let fx = common::fixture();
    let c = common::hr();
    let docs = obj(json!({"MEMORY.md": "x"}));
    let e = write::node_update(&fx.ws, "0001", None, Map::new(), docs, &opts(&c, "node_update", false, None)).unwrap_err();
    assert!(e.contains("not writable"), "{e}");
}

#[test]
fn delete_needs_confirmation_then_archives() {
    let fx = common::fixture();
    let c = common::hr();
    let v = write::node_delete(&fx.ws, "0002", None, "left the company", false, &opts(&c, "node_delete", false, None)).unwrap();
    assert!(v["confirmation_required"].is_string(), "{v}");
    assert!(!fx.read("people.jsonl").contains("\"op\": \"leave\", \"id\": \"0002\""));
    let token = v["confirm"].as_str().unwrap().to_string();
    let e = write::node_delete(&fx.ws, "0002", None, "left the company", false, &opts(&c, "node_delete", false, Some("wrong"))).unwrap();
    assert!(e["confirmation_required"].is_string());
    // resending the code alone is not an approval
    let e = write::node_delete(&fx.ws, "0002", None, "left the company", false, &opts(&c, "node_delete", false, Some(&token))).unwrap_err();
    assert!(e.contains("seogo approve"), "{e}");
    assert!(!fx.read("people.jsonl").contains("\"op\": \"leave\", \"id\": \"0002\""));
    // a person approves in a terminal (`seogo approve`), then the same code works once
    let v = write::node_delete(&fx.ws, "0002", None, "left the company", false, &opts(&c, "node_delete", true, None)).unwrap();
    assert!(v["approval"].as_str().unwrap().contains(&token), "{v}");
    seogo::approval::approve(fx.root(), &token).unwrap();
    let v = write::node_delete(&fx.ws, "0002", None, "left the company", false, &opts(&c, "node_delete", false, Some(&token))).unwrap();
    assert_eq!(v["ok"], true, "{v}");
    assert!(fx.root().join("people/0002-bora/PROFILE.md").exists(), "archive keeps files");
    assert_eq!(tools::get(&fx.ws, "0002", None, &[], &[]).unwrap()["fields"]["status"], "left");
    // purge is not allowed for this type
    assert!(write::node_delete(&fx.ws, "0001", None, "x", true, &opts(&c, "node_delete", false, None)).unwrap_err().contains("not allowed"));
}

#[test]
fn suspend_and_resume() {
    let fx = common::fixture();
    let c = common::hr();
    write::node_suspend(&fx.ws, "0002", None, "on leave", false, &opts(&c, "node_suspend", false, None)).unwrap();
    assert_eq!(tools::get(&fx.ws, "0002", None, &[], &[]).unwrap()["fields"]["status"], "dormant");
    let dev = tools::bundle(&fx.ws, "room", "Dev", &[], &[]);
    // dormant people leave the room; the room table still lists them
    assert!(dev.is_err() || !dev.unwrap().contains("(0002-bora)"));
    write::node_suspend(&fx.ws, "0002", None, "", true, &opts(&c, "node_resume", false, None)).unwrap();
    assert_eq!(tools::get(&fx.ws, "0002", None, &[], &[]).unwrap()["fields"]["status"], "active");
    assert!(tools::bundle(&fx.ws, "room", "Dev", &[], &[]).unwrap().contains("(0002-bora)"));
}

#[test]
fn invalid_write_is_refused_before_writing() {
    let fx = common::fixture();
    let c = common::hr();
    let before = fx.read("people.jsonl");
    // a second lead in team 01 breaks the count_per_group check -> refused
    let v = write::node_update(&fx.ws, "0002", None, obj(json!({"lead": true})), Map::new(), &opts(&c, "node_update", false, None));
    assert!(v.unwrap_err().contains("verification failed, nothing written"));
    assert_eq!(fx.read("people.jsonl"), before);
    assert!(!fx.root().join(".seogo/local/audit.jsonl").exists(), "nothing was written, so nothing is audited");
    // a write that fails after its files changed is audited and marked as rolled back
    seogo::txn::fault::set("check_after_write");
    let v = write::node_update(&fx.ws, "0002", None, obj(json!({"lead": true})), Map::new(), &opts(&c, "node_update", false, None));
    assert!(v.unwrap_err().contains("rolled back"));
    assert_eq!(fx.read("people.jsonl"), before);
    let log = fx.read(".seogo/local/audit.jsonl");
    assert!(log.contains("node_update") && log.lines().last().unwrap().contains("\"rolled_back\":true"), "{log}");
}

#[test]
fn failed_create_leaves_no_folder() {
    let fx = common::fixture();
    let c = common::hr();
    // the tag's department does not match the team -> check fails, before the
    // write and (as a rollback) after it
    for (after, says) in [(false, "nothing written"), (true, "rolled back")] {
        if after {
            seogo::txn::fault::set("check_after_write");
        }
        let mut f = new_person();
        f.insert("tag".into(), json!("🦉 [Dev·Eng] Eve Moss"));
        let e = write::node_create(&fx.ws, "person", f, Map::new(), &opts(&c, "node_create", false, None)).unwrap_err();
        assert!(e.contains(says), "{e}");
        assert!(!fx.root().join("people/0005-eve").exists(), "no folder is left");
        assert!(!fx.read("people.jsonl").contains("0005"));
    }
}

#[test]
fn concurrent_change_is_a_conflict() {
    let fx = common::fixture();
    let mut plan = Plan::default();
    plan.append_line(fx.root(), "people.jsonl", "{\"x\": 1}").unwrap();
    fx.write("people.jsonl", &(fx.read("people.jsonl") + "\n"));
    let ctx = Context { root: fx.root(), audit_log: ".seogo/local/audit.jsonl", actor: "t", room: "r", tool: "test", targets: vec![], protected: &[] };
    let e = plan.apply(&ctx, || Ok(())).unwrap_err();
    assert!(e.contains("conflict"), "{e}");
    assert!(!fx.read("people.jsonl").contains("{\"x\": 1}"));
}

#[test]
fn unsafe_paths_are_refused() {
    let fx = common::fixture();
    let mut plan = Plan::default();
    let drive = format!("{}:/x", "C");
    for bad in ["../x.md", "/etc/x", "a\\b", drive.as_str()] {
        assert!(plan.put(fx.root(), bad, Some(vec![])).is_err(), "{bad}");
    }
}

#[test]
fn resources_link_copy_archive() {
    let fx = common::fixture();
    let c = common::hr();
    fx.write("people/0001-ada/avatar.webp", "fakeimage");
    let a = write::RegisterArgs { owner: "Ada Lovelace", kind: "avatar", path: Some("people/0001-ada/avatar.webp"), source: None, description: "face" };
    let v = write::resource_register(&fx.ws, &a, &opts(&c, "resource_register", false, None)).unwrap();
    let id = v["id"].as_str().unwrap().to_string();
    let r = write::resource_get(&fx.ws, &id).unwrap();
    assert_eq!(r["hash_ok"], true);
    assert!(r["absolute_path"].as_str().unwrap().ends_with("people/0001-ada/avatar.webp"));
    // copy into the owner's folder
    fx.write("inbox/report.txt", "hello");
    let a = write::RegisterArgs { owner: "0003", kind: "file", path: None, source: Some("inbox/report.txt"), description: "" };
    write::resource_register(&fx.ws, &a, &opts(&c, "resource_register", false, None)).unwrap();
    assert_eq!(fx.read("people/0003-cy/files/report.txt"), "hello");
    assert_eq!(write::resource_list(&fx.ws, None, None, None).unwrap()["count"], 2);
    write::resource_delete(&fx.ws, &id, "old", false, &opts(&c, "resource_delete", false, None)).unwrap();
    assert_eq!(write::resource_list(&fx.ws, Some("0001"), None, None).unwrap()["count"], 0);
    assert!(fx.root().join("people/0001-ada/avatar.webp").exists());
    assert!(write::resource_delete(&fx.ws, &id, "x", true, &opts(&c, "resource_delete", false, None)).unwrap_err().contains("only copied"));
}

#[test]
fn permissions() {
    let fx = common::fixture();
    let cfg = fx.ws.config().unwrap();
    let req = |group, room, token, actor, write| perms::Request { group, node_type: Some("person"), room, room_token: token, actor, write };
    // reads are open
    assert!(perms::authorize(&cfg, &req("read", None, None, None, false)).is_ok());
    // writes need a room
    assert!(perms::authorize(&cfg, &req("memory", None, None, Some("a"), true)).unwrap_err().contains("room"));
    // members may write memory but not personas
    assert!(perms::authorize(&cfg, &req("memory", Some("Dev"), None, Some("a"), true)).is_ok());
    assert!(perms::authorize(&cfg, &req("persona", Some("Dev"), None, Some("a"), true)).is_err());
    // HR without or with a wrong token is refused
    assert!(perms::authorize(&cfg, &req("persona", Some("HR"), None, Some("a"), true)).is_err());
    let token = perms::issue_room_token(&cfg, "HR").unwrap();
    assert_eq!(perms::issue_room_token(&cfg, "HR").unwrap(), token, "stable token");
    assert!(perms::authorize(&cfg, &req("persona", Some("HR"), Some("nope"), Some("a"), true)).is_err());
    // a token of another room does not work either
    assert!(perms::authorize(&cfg, &req("persona", Some("Dev"), Some(&token), Some("a"), true)).is_err());
    let c = perms::authorize(&cfg, &req("persona", Some("HR"), Some(&token), Some("a"), true)).unwrap();
    assert_eq!(c.role, "hr");
    // actor is required for writes
    assert!(perms::authorize(&cfg, &req("persona", Some("HR"), Some(&token), None, true)).is_err());
    // role is limited to its types
    let mut r = req("persona", Some("HR"), Some(&token), Some("a"), true);
    r.node_type = Some("room");
    assert!(perms::authorize(&cfg, &r).is_err());
    assert!(perms::needs_confirm(&cfg, "node_end") && !perms::needs_confirm(&cfg, "node_update"));
}
