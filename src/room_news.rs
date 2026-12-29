//! A room that is open hears that its rules changed. `context_bundle` gives the text of a room a
//! code (`room:<8 hex>`, see `have`), and nobody asks for it again as long as they do not know that
//! it is an older one. So every MCP session remembers which rooms it got, and the first answer after
//! a change says so once.
//!
//! It is kept in memory only, and goes with the session: after a restart of the server, and in a
//! program that uses no sessions, nothing is said, as before. The texts of single personas are not in
//! the code.

use crate::bundle;
use crate::store::{Snapshot, Workspace};
use rmcp::model::{CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

/// Rooms of one session.
const ROOMS: usize = 8;
/// An answer does not wait longer for this: the next one says it then.
pub(crate) const LIMIT: Duration = Duration::from_secs(2);

/// A room as the caller of `context_bundle` names it: the bundle, and an id or a name.
pub(crate) type Asked = (String, String);

/// What a room is now.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Found {
    bundle: String,
    asked: String,
    /// The id of the record: a room can be asked for by its name.
    id: String,
    code: String,
}

struct Room {
    bundle: String,
    /// (Until a server said it: what the call named.)
    id: String,
    /// The code of the text that the session has.
    has: String,
    /// The last code it was told about.
    told: Option<String>,
}

#[derive(Default)]
struct State {
    rooms: Vec<Room>,
    /// The state of the folder that was looked at last.
    seen: Weak<Snapshot>,
}

#[derive(Default, Clone)]
pub(crate) struct News(Arc<Mutex<State>>);

/// The code in the card, which comes first in the text. A card that leaves nobody to choose has none.
fn code_in(text: &str) -> Option<String> {
    let text = text.split_inclusive("\n\n").take(2).collect::<String>();
    let mut all = text.match_indices("room:").filter_map(|(i, _)| text.get(i..i + 13));
    all.find(|c| c[5..].bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))).map(String::from)
}

/// The rooms as this folder has them now, without those that have no card or cannot be made.
pub(crate) fn find(s: &Snapshot, rooms: &[Asked]) -> Vec<Found> {
    let one = |(name, key): &Asked| {
        let (id, code) = bundle::room_code(&s.cfg, &s.graph, name, key)?;
        Some(Found { bundle: name.clone(), asked: key.clone(), id, code })
    };
    rooms.iter().take(ROOMS + 1).filter_map(one).collect()
}

/// The room of a call that brings its card.
pub(crate) fn asked(r: &CallToolRequestParams) -> Option<Asked> {
    let a = r.arguments.as_ref().filter(|_| r.name == "context_bundle")?;
    let whole = matches!(a.get("mode").and_then(Value::as_str), None | Some("full")) && a.get("offset").and_then(Value::as_u64).unwrap_or(0) == 0;
    let text = |k: &str| a.get(k).and_then(Value::as_str).map(String::from);
    whole.then(|| Some((text("name")?, text("id")?)))?
}

impl News {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The rooms to look at after a call: those the session has, and the one it asks for.
    pub fn rooms(&self, asked: Option<Asked>) -> Vec<Asked> {
        self.state().rooms.iter().map(|r| (r.bundle.clone(), r.id.clone())).chain(asked).collect()
    }

    /// The answer of a call, with a word about rooms that changed since the session got them.
    /// `found`: what the server that answered says of them, else this process looks (`reads`: it
    /// serves nobody else and looks at the files itself).
    pub async fn with(&self, ws: &Arc<Workspace>, reads: bool, asked: Option<Asked>, found: Option<Vec<Found>>, r: CallToolResponse) -> CallToolResponse {
        let CallToolResponse::Complete(res) = r else { return r };
        // (an answer that failed says why; the next one has room for this)
        let text = res.content.first().and_then(|c| c.as_text()).filter(|_| res.content.len() == 1 && res.is_error != Some(true));
        let Some(text) = text.map(|t| t.text.clone()) else { return res.into() };
        // (the texts of single people name the code of a room that they do not bring)
        let got = asked.filter(|_| !bundle::is_only_people(&text)).map(|a| (a, code_in(&text)));
        let rooms = self.rooms(got.as_ref().map(|(a, _)| a.clone()));
        if rooms.is_empty() {
            return res.into();
        }
        let found = match found {
            Some(f) => f,
            None => {
                let (this, ws, new) = (self.clone(), ws.clone(), got.is_some());
                let look = tokio::task::spawn_blocking(move || {
                    let s = if reads { ws.snapshot().ok() } else { ws.shown() }?;
                    let now = Arc::downgrade(&s);
                    if !new && this.state().seen.ptr_eq(&now) {
                        return None;
                    }
                    Some((find(&s, &rooms), now))
                });
                let Ok(Ok(Some((found, now)))) = tokio::time::timeout(LIMIT, look).await else {
                    self.news(got, Vec::new());
                    return res.into();
                };
                self.state().seen = now;
                found
            }
        };
        match self.news(got, found) {
            said if said.is_empty() => res.into(),
            said => add(res, &text, &said.join(" ")).into(),
        }
    }

    /// Note the room that came with this answer, and say which are another text now. A room that is not
    /// in `found` (an older server, or one that took too long) is known by the code in its card.
    fn news(&self, got: Option<(Asked, Option<String>)>, found: Vec<Found>) -> Vec<String> {
        let all = &mut self.state().rooms;
        for r in all.iter_mut() {
            if let Some(f) = found.iter().find(|f| f.bundle == r.bundle && f.asked == r.id) {
                r.id = f.id.clone();
            }
        }
        if let Some(((bundle, key), code)) = got
            && let f = found.iter().find(|f| f.bundle == bundle && f.asked == key)
            && let Some(has) = code.or_else(|| f.map(|f| f.code.clone()))
        {
            let id = f.map_or(key, |f| f.id.clone());
            all.retain(|r| (&r.bundle, &r.id) != (&bundle, &id));
            all.push(Room { bundle, id, has, told: None });
            let more = all.len().saturating_sub(ROOMS);
            all.drain(..more);
        }
        let mut out = Vec::new();
        for r in all.iter_mut() {
            let Some(f) = found.iter().find(|f| f.bundle == r.bundle && f.id == r.id) else { continue };
            if f.code == r.has {
                r.told = None;
            } else if r.told.as_ref() != Some(&f.code) {
                r.told = Some(f.code.clone());
                out.push(format!(
                    "The rules or personas of this room changed. Before your next answer call context_bundle(name={}, id={}) again, with your have ({} is the old text).",
                    json!(r.bundle),
                    json!(r.id),
                    r.has
                ));
            }
        }
        out
    }
}

/// A field in JSON, a last line in a text.
fn add(mut res: CallToolResult, text: &str, said: &str) -> CallToolResult {
    let text = match serde_json::from_str::<Value>(text) {
        Ok(Value::Object(mut o)) => {
            o.insert("room_changed".into(), json!(said));
            Value::Object(o).to_string()
        }
        _ => format!("{}\n<!-- seogo: room_changed: {} -->\n", text.trim_end(), said.replace("--", "- -")),
    };
    res.content = vec![ContentBlock::text(text)];
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The server that answered was an older one, or took too long to say how the room is.
    #[test]
    fn a_room_is_known_by_the_code_in_its_card_alone() {
        let asked = || ("session".to_string(), "Dev".to_string());
        let found = |code: &str| vec![Found { bundle: "session".into(), asked: "Dev".into(), id: "01".into(), code: code.into() }];
        let [old, new] = ["room:00000001", "room:00000002"];
        let news = News::default();
        assert!(news.news(Some((asked(), Some(old.to_string()))), Vec::new()).is_empty());
        assert_eq!(news.rooms(None), [asked()]);
        assert!(news.news(None, found(old)).is_empty());
        let said = news.news(None, found(new));
        assert!(said.len() == 1 && said[0].contains(old), "{said:?}");
        assert!(news.news(None, found(new)).is_empty());
        // read again, and now the server says which one it is: one room, not two
        assert!(news.news(Some((asked(), Some(new.to_string()))), found(new)).is_empty());
        assert_eq!(news.rooms(None), [("session".to_string(), "01".to_string())]);
    }
}
