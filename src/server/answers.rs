//! What the tools answer: the texts and errors as JSON, and the parts of a long text.

use serde_json::{Value, json};

/// Compact JSON, with what there is to say about names that were asked for.
pub(super) fn ok(mut v: Value) -> Result<String, String> {
    let names = crate::names::noted();
    if let Some(o) = v.as_object_mut().filter(|_| !names.is_empty()) {
        o.insert("name_note".into(), json!(names.join("; ")));
    }
    Ok(serde_json::to_string(&v).unwrap())
}

/// Codes with their hints that more than one text has.
const CONFLICT: (&str, &str) = ("conflict", "the target changed since it was read; read it again and retry");
const AMBIGUOUS: (&str, &str) = ("ambiguous", "give `type`, or use the exact id (node_search shows types and ids)");
const NOT_FOUND: (&str, &str) = ("not_found", "use node_search to find the exact id");
const CHECK_FAILED: (&str, &str) = ("check_failed", "nothing was written because the workspace checks fail with this change; fix the input");
const INVALID: (&str, &str) = ("invalid_argument", "see the tool's input schema and description");

/// Whether nothing is there under a name that was asked for. The name is in the text and may
/// have any word in it, so only what stands before it counts.
fn finds_nothing(message: &str) -> bool {
    let before = message.split('"').next().unwrap_or_default();
    message.starts_with("nothing matches ")
        || message.starts_with("no page matches ")
        || before.starts_with("no ") && (before.contains(" matches ") || before.contains(" has the id or alias "))
}

/// An error as `{"error": {"code", "message", "hint"}}`.
///
/// What a text begins with is looked at first: further on are paths, titles and values, which
/// may have the words of another error in them.
pub fn error_json(message: &str) -> String {
    let m = message.to_lowercase();
    let has = |xs: &[&str]| xs.iter().any(|x| m.contains(x));
    let (code, hint) = if message.starts_with(crate::store::UNREADABLE) {
        (
            "unreadable",
            "nothing is wrong with the request, and it wrote nothing: put right what the message names, or wait when somebody is changing it, then ask again",
        )
    } else if message.starts_with(crate::accept::NOT_ACCEPTED) {
        ("not_accepted", "this try writes nothing, now or later: send the same request again, with the same request_id")
    } else if message.starts_with("cannot undo") {
        if message.contains(crate::undo::AGAIN) {
            ("conflict", crate::undo::LATER)
        } else if message.contains("not found among") {
            ("not_found", "workspace_undo without id lists the last writes of this room with their numbers")
        } else {
            ("unavailable", "the message says why; write the right content with the usual tool. The same undo is refused again")
        }
    } else if message.starts_with(crate::requests::REUSED) {
        ("request_id_reused", "use a new request_id for a new write; to repeat a write, send exactly the same arguments")
    } else if message.starts_with("conflict:") {
        CONFLICT
    } else if message.starts_with("verification failed") {
        CHECK_FAILED
    } else if message.starts_with("invalid arguments:") {
        INVALID
    } else if finds_nothing(message) {
        // (before the names of those it may have meant)
        if message.contains("; writes need an exact id or alias. Did you mean: ") { AMBIGUOUS } else { NOT_FOUND }
    } else if has(&["not approved yet", "approval "]) {
        ("approval_required", "show the dry run to the owner; the owner runs `seogo approve <code>` in a terminal; then call again with confirm")
    } else if has(&["may not use", "room token", "room_token", "need `room`", "need `actor`", "differs from the identity"]) {
        ("permission_denied", "check room, room_token and actor; a room's token comes from `seogo token --room <name>`")
    } else if has(&["conflict:"]) {
        CONFLICT
    } else if has(&[crate::txn::HELD]) {
        ("busy", "close the file in the program that has it open (an editor, a backup, a viewer), then send the same request again")
    } else if has(&["no space left", "not enough space", "os error 112)", "disk full", "database or disk is full"]) {
        ("unavailable", "the disk of this computer is full and nothing was written: tell the user, free some space, then send the same request again")
    } else if has(&["protected path"]) {
        ("forbidden_path", "this path is never written by seogo tools")
    } else if has(&["timed out"]) {
        ("busy", "another write is running; retry shortly (the message names the lock file)")
    } else if has(&["matches several", "ambiguous", "did you mean"]) {
        AMBIGUOUS
    } else if has(&["no page matches", "nothing matches", "not found", "has the id or alias", "no node", "unknown bundle", "unknown type", "unknown resource"])
        || m.starts_with("no ")
    {
        NOT_FOUND
    } else if has(&["disabled", "read_only", "read-only", "not configured", "is not writable"]) {
        ("unavailable", "this workspace does not allow it (see workspace_types and the config)")
    } else if has(&["verification failed"]) {
        CHECK_FAILED
    } else {
        INVALID
    };
    // a wiki_page_update / wiki_page_move expect_sha conflict names the page's current hash
    let hint = match message.split_once("current sha256 ").map(|(_, r)| r.trim_end_matches(')')) {
        Some(sha) if code == "conflict" => format!(
            "the page changed since it was read; its current sha256 is {sha}: read it again with wiki_page_get, merge your change, and retry with expect_sha={sha}"
        ),
        _ => hint.to_string(),
    };
    json!({"error": {"code": code, "message": message, "hint": hint}}).to_string()
}

/// The code [`error_json`] gives a message.
pub(crate) fn error_code(message: &str) -> &'static str {
    match crate::calllog::error_of(&error_json(message)).0.as_str() {
        "not_found" => "not_found",
        "ambiguous" => "ambiguous",
        _ => "",
    }
}

pub(super) fn fail(e: String) -> String {
    error_json(&e)
}

/// A lookup error: an ambiguous one adds its own hint and the candidates
/// (`{type, id, label, status}`) to the error object.
pub(super) fn fail_lookup(e: crate::bundle::LookupError) -> String {
    let mut v: Value = serde_json::from_str(&error_json(&e.message)).unwrap();
    if let Some(h) = e.hint {
        v["error"]["hint"] = json!(h);
    }
    if !e.candidates.is_empty() {
        // the code from the candidates, not from words a label may contain
        v["error"]["code"] = json!("ambiguous");
        v["error"]["candidates"] = json!(e.candidates);
    }
    v.to_string()
}

/// A tool result with `isError` and the JSON error as its text.
pub(super) fn tool_error(message: &str) -> rmcp::model::CallToolResponse {
    rmcp::model::CallToolResult::error(vec![rmcp::model::ContentBlock::text(error_json(message))]).into()
}

/// Default `limit` of `resource_list`.
pub(crate) const RESOURCES: usize = 200;

/// Largest `limit` a list tool takes.
pub const MAX_LIMIT: usize = 1000;

/// Tools that still answer when they are called but are not listed any more:
/// `node_get` does what they did. They stay until 0.5.0 at least.
pub const UNLISTED: &[&str] = &["node_query", "resource_get"];

/// The answer of such a tool, with what to call instead.
pub(super) fn unlisted(mut v: Value, tool: &str) -> Result<String, String> {
    if let Some((_, new, how)) = crate::agents::TOOL_RENAMES.iter().find(|(old, ..)| *old == tool) {
        v["deprecated"] = json!(format!("{tool} goes away in a later version; use {}", format!("{new} {how}").trim_end()));
    }
    ok(v)
}

/// A list limit: the default when absent, else 1 to [`MAX_LIMIT`] (0 would
/// return the same `next` offset forever).
pub(crate) fn lim(v: Option<usize>, default: usize) -> Result<usize, String> {
    match v {
        None => Ok(default),
        Some(n) if (1..=MAX_LIMIT).contains(&n) => Ok(n),
        Some(n) => Err(format!("limit {n} is out of range: use 1 to {MAX_LIMIT}")),
    }
}

/// Keep `items` within offset/limit/max_bytes; add count, truncated and next.
/// The first item is always kept so paging moves on; if it alone is over
/// `max_bytes` the result says `item_over_max_bytes`.
pub(crate) fn page_list(mut v: Value, key: &str, offset: usize, limit: usize, max_bytes: usize, tool: &str) -> Value {
    let arr = v[key].as_array().cloned().unwrap_or_default();
    let more_known = arr.len();
    let mut items: Vec<Value> = arr.into_iter().skip(offset).take(limit).collect();
    if max_bytes > 0 {
        let mut shell = v.clone();
        shell[key] = json!([]);
        let mut size = serde_json::to_string(&shell).unwrap().len() + 120;
        let mut keep = 0;
        for x in &items {
            let n = serde_json::to_string(x).unwrap().len() + 1;
            if keep > 0 && size + n > max_bytes {
                break;
            }
            if keep == 0 && size + n > max_bytes {
                v["item_over_max_bytes"] = json!(true);
            }
            size += n;
            keep += 1;
        }
        items.truncate(keep);
    }
    let shown = items.len();
    v[key] = Value::Array(items);
    v["count"] = json!(shown);
    if offset.saturating_add(shown) < more_known {
        v["truncated"] = json!(true);
        v["next"] = json!({"offset": offset + shown, "hint": format!("call {tool} again with offset={}", offset + shown)});
    }
    v
}

/// A part of `text` from byte `offset`, at most `max` bytes, ending at a line
/// end (or a heading when one is near). Returns (part, next offset).
pub fn text_part(text: &str, offset: usize, max: usize) -> (&str, Option<usize>) {
    let start = crate::util::floor_boundary(text, offset);
    let rest = &text[start..];
    if max == 0 || rest.len() <= max {
        return (rest, None);
    }
    let window = &rest[..crate::util::floor_boundary(rest, max)];
    // prefer ending before a top-level heading in the second half
    let cut =
        window.rfind("\n# ").filter(|&i| i >= max / 2).map(|i| i + 1).or_else(|| window.rfind('\n').map(|i| i + 1)).filter(|&i| i > 0).unwrap_or(window.len());
    // always move on: a limit smaller than the next character still returns that character
    let cut = if cut == 0 { rest.chars().next().map_or(0, char::len_utf8) } else { cut };
    (&rest[..cut], Some(start + cut))
}

/// Top-level sections ("# " headings) of a text with their byte offsets and sizes.
pub(super) fn sections(text: &str) -> Vec<Value> {
    let mut starts: Vec<(usize, &str)> = Vec::new();
    let mut pos = 0;
    for line in text.split_inclusive('\n') {
        if let Some(h) = line.strip_prefix("# ") {
            starts.push((pos, h.trim_end()));
        }
        pos += line.len();
    }
    if starts.first().is_none_or(|s| s.0 > 0) {
        starts.insert(0, (0, "(start)"));
    }
    let mut out = Vec::new();
    for (k, (off, h)) in starts.iter().enumerate() {
        let end = starts.get(k + 1).map(|x| x.0).unwrap_or(text.len());
        out.push(json!({"heading": h, "offset": off, "bytes": end - off}));
    }
    out
}

/// Strip full diffs from a dry run unless they were asked for.
pub(super) fn dry_view(mut v: Value, diff: bool) -> Value {
    if !diff && let Some(files) = v.get_mut("files").and_then(Value::as_array_mut) {
        for f in files {
            if let Some(o) = f.as_object_mut() {
                o.remove("diff");
            }
        }
        v["hint"] = json!("call again with diff=true to see the full changes");
    }
    v
}
