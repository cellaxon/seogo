//! One call of a write tool, by its name and arguments: the order in which its number is
//! looked up, the tool runs and its answer is remembered. It knows nothing of who sent
//! the call or how: the MCP server calls it with what it was sent, and the writes that
//! are no tool call [`requests::once`] themselves.

use crate::fail::{Fail, Kind};
use crate::requests::{self, Once, Request};
use crate::server::{error_json, only_shows};
use crate::store::Workspace;
use serde_json::{Map, Value, json};

/// The text of an answer, or of an error as [`error_json`] has it.
pub(crate) type Said = Result<String, String>;

/// Run a write tool, at most once per `request_id`. `may_repeat`: whether this caller
/// may have an answer from before.
pub(crate) fn write(
    ws: &Workspace,
    tool: &str,
    mut args: Map<String, Value>,
    may_repeat: impl FnOnce(&Map<String, Value>) -> Result<(), String>,
    run: impl FnOnce(Map<String, Value>) -> Said,
) -> Said {
    // saving again is right: an old answer would say nothing about now
    if only_shows(tool, &args) || args.get("dry_run") == Some(&Value::Bool(true)) || tool == crate::saver::FLUSH {
        return run(args);
    }
    let Some(id) = args.get("request_id").and_then(Value::as_str) else {
        // every answer has a number: it is the one to undo the write with
        let own = requests::Own::new();
        return run(args).map(|text| match serde_json::from_str::<Value>(&text) {
            // (with a confirmation still to come nothing was written yet)
            Ok(mut v) if v.is_object() && v.get("confirmation_required").is_none() => {
                v["request_id"] = json!(own.0);
                v.to_string()
            }
            _ => text,
        });
    };
    let request = Request::new(id, tool, &args).map_err(Fail::from);
    let asked = args.clone();
    let done = request.and_then(|r| {
        requests::once(ws, &r, |day| {
            if tool == "memory_add" && args.get("date").is_none_or(Value::is_null) {
                args.insert("date".into(), json!(day));
            }
            run(args)
        })
    });
    match done {
        Ok(Once::Now { said, text }) => said.map(|_| text.clone()).map_err(|_| text),
        Ok(Once::Before(answer)) => may_repeat(&asked).map(|()| answer).map_err(|e| error_json(&e)),
        Err(e) if tool == crate::undo::TOOL && e.is(Kind::Reused) => {
            Err(error_json(&format!("{e}. The number of the write to undo goes in `id`; request_id is a new number for the undo")))
        }
        Err(e) => Err(error_json(&e.text)),
    }
}
