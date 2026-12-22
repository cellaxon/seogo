//! `seogo call` and `seogo memory add`: hand the work to the server that runs
//! for the workspace, or do it in this process when there is none.
//!
//! A write whose answer got lost is never done here as well: the server may
//! still write it. The command says so and names the request number, with
//! which the same write can be sent again. Only `memory add` keeps the entry
//! in its queue, under the same number.

use seogo::accept::NOT_ACCEPTED;
use seogo::client::{self, Reach};
use seogo::requests::{self, Request, Start};
use seogo::server::{self, Seogo};
use seogo::store::Workspace;
use seogo::{pending, perms, tools, util};
use serde_json::{Map, Value, json};
use std::time::{Duration, Instant};

/// Run one tool. Returns (is_error, text).
pub fn call(ws: Workspace, tool: &str, mut args: Map<String, Value>, id: Option<String>, direct: bool, wait: Duration) -> Result<(bool, String), String> {
    // a tool only the server knows may write
    let writes = Seogo::writes(tool).unwrap_or(true);
    if let Some(id) = &id {
        if !writes {
            return Err(format!("--request-id is for writes; {tool} only reads"));
        }
        if args.insert("request_id".into(), json!(id)).is_some_and(|old| old != json!(id)) {
            return Err("--request-id differs from request_id in --json".into());
        }
    }
    if writes && Seogo::writes(tool).is_some() && args.get("dry_run") != Some(&json!(true)) && args.get("request_id").is_none_or(Value::is_null) {
        args.insert("request_id".into(), json!(requests::new_id()));
    }
    if !direct {
        match client::call(&ws, tool, &args, "", wait)? {
            Reach::NoServer => {}
            Reach::Answer { version, is_error, text } => {
                if is_error && let Some(note) = client::other_build(&version, tool, &args, &text) {
                    eprintln!("seogo: {note}");
                }
                return Ok((is_error, text));
            }
            Reach::Refused { why, hint, .. } if writes => return Ok((true, refused(&why, hint))),
            Reach::Silent { sent, why } if writes => return Ok((true, silent(tool, args["request_id"].as_str(), sent, &why))),
            Reach::Refused { why, .. } | Reach::Silent { why, .. } => eprintln!("seogo: no answer from the server ({why}); reading the files directly"),
        }
    }
    server::call_tool(ws, tool, Value::Object(args))
}

fn refused(why: &str, hint: &str) -> String {
    json!({"error": {"code": "server_refused", "message": format!("{why}; nothing was written"), "hint": hint}}).to_string()
}

/// The answer to a write the server did not answer.
fn silent(tool: &str, id: Option<&str>, sent: bool, why: &str) -> String {
    let message = if sent {
        format!("no answer from the server ({why}): it is not known whether this was written")
    } else {
        format!("the server does not answer ({why}); the request was not sent and nothing was written")
    };
    let again = match id {
        Some(id) => format!(
            "send exactly the same request with the same number, now or later: seogo call {tool} --request-id {id} --json ...; it is never written twice"
        ),
        None => "read the target before you try again".into(),
    };
    json!({"error": {"code": "no_answer", "message": message, "hint": again}, "request_id": id}).to_string()
}

/// The arguments of `seogo memory add`.
pub struct Add {
    pub owner: String,
    pub text: String,
    pub tags: Vec<String>,
    pub date: Option<String>,
    pub room: String,
    pub room_token: Option<String>,
    pub actor: String,
    pub dry_run: bool,
    pub lock_wait: u64,
    pub no_queue: bool,
    pub request_id: Option<String>,
    pub direct: bool,
}

/// Add one memory entry. Returns (exit code, answer): 0 written (or already
/// there), 2 queued.
pub fn memory_add(ws: &Workspace, a: &Add) -> Result<(i32, Value), String> {
    if a.room.trim().is_empty() || a.actor.trim().is_empty() {
        return Err("memory add needs --room and --actor (recorded in the audit log)".into());
    }
    let mut args = Map::new();
    let given = json!({"id": a.owner, "text": a.text, "tags": a.tags, "date": a.date, "room": a.room, "room_token": a.room_token, "actor": a.actor});
    args.extend(given.as_object().cloned().unwrap_or_default().into_iter().filter(|(_, v)| !v.is_null()));
    let id = a.request_id.clone().unwrap_or_else(requests::new_id);
    let request = Request::new(&id, "memory_add", &args)?;
    if a.dry_run {
        args.insert("dry_run".into(), json!(true));
    } else {
        args.insert("request_id".into(), json!(id));
    }
    if !a.direct {
        let limit = Duration::from_secs(a.lock_wait);
        let until = Instant::now() + limit;
        loop {
            match client::call(ws, "memory_add", &args, "cli", limit.max(Duration::from_secs(10)))? {
                Reach::NoServer => break,
                Reach::Answer { is_error: false, text, .. } => return Ok((0, serde_json::from_str(&text).map_err(|e| format!("the server's answer: {e}"))?)),
                Reach::Answer { version, text, .. } => {
                    let e: Value = serde_json::from_str(&text).unwrap_or_default();
                    let message = e["error"]["message"].as_str().unwrap_or(&text).to_string();
                    if let Some(note) = client::other_build(&version, "memory_add", &args, &text) {
                        let error = format!("{message}\n{note}");
                        return if a.dry_run { Err(error) } else { queue(ws, a, &request, &error) };
                    }
                    if !matches!(e["error"]["code"].as_str(), Some("not_accepted" | "busy")) || a.dry_run {
                        return Err(message);
                    }
                    // the owner's lock is held; the server gives up after a few seconds
                    if Instant::now() < until {
                        std::thread::sleep(Duration::from_millis(100));
                        continue;
                    }
                    return queue(ws, a, &request, &message);
                }
                Reach::Refused { why, hint, queue: may_wait } if !a.dry_run => {
                    let error = format!("{why}; nothing was written. {hint}");
                    return if may_wait { queue(ws, a, &request, &error) } else { Err(error) };
                }
                Reach::Refused { why, .. } | Reach::Silent { why, .. } if a.dry_run => {
                    eprintln!("seogo: no answer from the server ({why}); checking against the files directly");
                    break;
                }
                Reach::Refused { why, .. } => return Err(why),
                Reach::Silent { sent, why } => {
                    let what = if sent { "it is not known whether the entry was written" } else { "nothing was sent" };
                    return queue(ws, a, &request, &format!("no answer from the server ({why}); {what}")).map_err(|e| format!("{e} (request_id {id})"));
                }
            }
        }
    }
    let caller = authorize(ws, a)?;
    if a.dry_run {
        return Ok((0, plan(ws, a)?));
    }
    let ticket = match requests::start(ws, &request) {
        Ok(Start::Done(answer)) => return Ok((0, serde_json::from_str(&answer).map_err(|e| e.to_string())?)),
        Ok(Start::Run(t)) => t,
        // the number cannot be recorded: the state folder cannot be written
        Err(e) if e.starts_with(NOT_ACCEPTED) => return queue(ws, a, &request, &e),
        Err(e) => return Err(e),
    };
    // every check first (a refused entry is never queued)
    let planned = match plan(ws, a) {
        Ok(p) => p,
        Err(e) => {
            ticket.finish(true, "");
            return Err(e);
        }
    };
    let done = |t: requests::Ticket, v: &Value| serde_json::from_str(&t.finish(false, &v.to_string())).map_err(|e| e.to_string());
    if planned.get("duplicate").is_some() {
        return Ok((0, done(ticket, &planned)?));
    }
    let owner = planned["would_add"]["owner"].as_str().unwrap_or_default();
    let date = a.date.clone().unwrap_or_else(|| ticket.date.clone());
    let written = tools::memory_lock_free(ws, owner, Duration::from_secs(a.lock_wait)).and_then(|_| add(ws, a, Some(&date), false));
    match written {
        Ok(v) => {
            if v.get("duplicate").is_none() {
                tools::audit_memory(ws, &caller, "memory_add", owner, &[v["item"]["id"].as_str().unwrap_or_default()], &Default::default())?;
            }
            Ok((0, done(ticket, &v)?))
        }
        Err(e) => {
            ticket.finish(true, "");
            queue(ws, a, &request, &e)
        }
    }
}

fn authorize(ws: &Workspace, a: &Add) -> Result<perms::Caller, String> {
    perms::authorize(
        &*ws.config()?,
        &perms::Request { group: "memory", node_type: None, room: Some(&a.room), room_token: a.room_token.as_deref(), actor: Some(&a.actor), write: true },
    )
}

fn source(a: &Add) -> String {
    format!("cli:{}:{}", a.room, a.actor)
}

fn add(ws: &Workspace, a: &Add, date: Option<&str>, dry_run: bool) -> Result<Value, String> {
    tools::memory_add(ws, tools::NewMemory { owner: &a.owner, text: &a.text, tags: &a.tags, date, source: &source(a), dry_run, ..Default::default() })
}

/// Every check of the entry, without writing.
fn plan(ws: &Workspace, a: &Add) -> Result<Value, String> {
    add(ws, a, a.date.as_deref(), true)
}

/// Keep an entry that could not be written now, after the same checks as a
/// write. It keeps its request number, so it is not added twice if the
/// server wrote it after all.
fn queue(ws: &Workspace, a: &Add, r: &Request, error: &str) -> Result<(i32, Value), String> {
    if a.no_queue {
        return Err(error.into());
    }
    authorize(ws, a)?;
    let planned = plan(ws, a).map_err(|e| format!("{e} ({error})"))?;
    if planned.get("duplicate").is_some() {
        return Ok((0, planned));
    }
    let item = &planned["would_add"];
    let s = |k: &str| item[k].as_str().unwrap_or_default().to_string();
    let e = pending::MemoryEntry {
        owner: s("owner"),
        text: a.text.clone(),
        tags: a.tags.clone(),
        date: s("date"),
        expires: None,
        source: source(a),
        room: a.room.clone(),
        actor: a.actor.clone(),
        request: Some((r.id.clone(), r.hash.clone())),
        config: Some(pending::config_name(ws)),
    };
    let f = pending::enqueue(&ws.root, &e, error)?;
    Ok((
        2,
        json!({
            "queued": true,
            "file": util::display_path(&f),
            "error": error,
            "request_id": r.id,
            "note": "not written yet; `seogo memory pending --apply` or the next server start writes it"
        }),
    ))
}
