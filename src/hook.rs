//! `seogo hook <client>`: what the hooks say that `seogo setup` puts into the settings of a client
//! ([`crate::connect::compact`]): what a summary of a conversation should keep, and after it that the
//! room has to be prepared again. It reads no workspace and asks no server, so it says the same
//! whatever became of them; the room itself says more in its document, which the conversation has.

use crate::connect::embedded::{EVENTS, Event};
use serde_json::Value;

/// Most of what a client tells a hook that is read.
const MAX_INPUT: u64 = 1 << 20;

/// What to say about `input`, the event as the client describes it. None: nothing.
pub fn says(input: &str, lang: &str, bundle: &str) -> Option<String> {
    let v: Value = serde_json::from_str(input.trim_start_matches('\u{feff}')).ok()?;
    // a helper with a task of its own is in no room
    if v["agent_id"].as_str().is_some_and(|a| !a.is_empty()) {
        return None;
    }
    let is = |e: &&Event| v["hook_event_name"] == e.name && e.matcher.is_none_or(|m| v["source"] == m);
    let e = EVENTS.iter().find(is)?;
    let text = e.texts.iter().find(|(l, _)| *l == lang).or(e.texts.first())?.1;
    Some(crate::connect::fill(text, &[("bundle", bundle)]))
}

/// The command. It never fails: whatever is wrong, the client goes on as without it. (For one of these
/// events the exit code 2 would stop the client from making the conversation shorter.)
pub fn run(lang: &str, bundle: &str) {
    use std::io::{Read as _, Write as _};
    let mut input = Vec::new();
    let _ = std::io::stdin().take(MAX_INPUT).read_to_end(&mut input);
    if let Some(t) = says(&String::from_utf8_lossy(&input), lang, bundle) {
        let _ = std::io::stdout().write_all(t.as_bytes());
    }
}
