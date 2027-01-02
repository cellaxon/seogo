//! MCP server (stdio or shared loopback HTTP): the tools, who may call them and
//! how a call is answered. The shapes of the requests are in [`requests`], those of
//! the answers in [`answers`], HTTP in [`http`], which server runs in [`instance`],
//! and `seogo init` in [`init`].
//!
//! The server never opens network connections; HTTP listens on 127.0.0.1
//! only and checks the Host header. It runs commands only when the owner
//! opts in: `[commit.schedule]` runs git, and hooks run only from the per-PC
//! local config (argv, no shell, in the workspace, with a timeout).

mod answers;
mod http;
mod init;
mod instance;
mod requests;

use crate::memory::ListFilter;
use crate::perms::{self, Caller};
use crate::store::{Workspace, going_on};
use crate::{catalog, files, keep, pictures, resources, tools, wiki, write};
pub use answers::{MAX_LIMIT, UNLISTED, error_json, text_part};
pub(crate) use answers::{RESOURCES, error_code, lim, page_list};
use answers::{dry_view, fail, fail_lookup, ok, sections, tool_error, unlisted};
pub(crate) use http::serves;
pub use http::{MAX_BODY, bearer_ok, call_tool, origin_ok, run, run_with, service};
pub use init::{InitAnswers, InitOptions, ensure_gitignore, init_interactive, init_options, init_with, missing_setup, render_init, write_setup};
pub(crate) use init::{fill, read_config, usual_answers};
pub(crate) use instance::{Running, already_running, running, state_dir};
pub use instance::{instance_key, load_or_create_token, random_token, status};
use requests::READ_WHO;
pub use requests::*;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{Implementation, ServerCapabilities, ServerConfig};
use rmcp::{ServerHandler, tool, tool_handler, tool_router};
use serde_json::{Map, Value, json};
use std::sync::Arc;

/// Whether this call of a write tool only lists or shows something.
pub fn only_shows(tool: &str, args: &Map<String, Value>) -> bool {
    crate::resolve::only_shows(tool, args.get("keep")) || crate::undo::only_shows(tool, args.get("id"))
}

#[derive(Clone)]
pub struct Seogo {
    ws: Arc<Workspace>,
    hooks: crate::config::HooksConfig,
    tool_router: ToolRouter<Self>,
    /// Where every tool call is logged (None: not logged; see [`crate::calllog`]).
    log: Option<Arc<crate::calllog::CallLog>>,
    /// How calls arrive when not over HTTP: "stdio", or "call" for `seogo call`.
    via: &'static str,
    /// Who sent the call when not an MCP client: "cli" for the command line,
    /// "stdio" for a stdio server.
    client: Option<&'static str>,
    /// What the `source` of a new memory entry starts with.
    source: &'static str,
    /// Longest a write waits before it is accepted.
    accept: std::time::Duration,
    /// Set in a stdio server that hands its calls to the HTTP server.
    forward: Option<Arc<Forward>>,
    /// The rooms that this session got ([`crate::room_news`]).
    rooms: crate::room_news::News,
}

/// How a stdio server hands calls to the HTTP server of its workspace. It looks
/// for one at every call, so either may start or stop at any time.
#[derive(Default)]
struct Forward {
    /// When the HTTP server last left a call without an answer.
    silent: std::sync::Mutex<Option<std::time::Instant>>,
}

impl Forward {
    /// How long a write waits for its answer: MCP clients often give up after 60 s.
    const WRITE: std::time::Duration = std::time::Duration::from_secs(50);
    /// How long a read waits; then it is answered from the files.
    const READ: std::time::Duration = std::time::Duration::from_secs(20);
    /// How long reads then stay with the files.
    const PAUSE: std::time::Duration = std::time::Duration::from_secs(60);
}

/// What came of handing a call on.
enum Handed {
    /// The HTTP server answered (and logged the call).
    Answer(rmcp::model::CallToolResponse, Vec<crate::room_news::Found>),
    /// It did not: the error for a write.
    Failed(rmcp::model::CallToolResponse),
    /// This server runs the call itself.
    Here,
}

impl Seogo {
    pub fn new(ws: Arc<Workspace>) -> Self {
        Self::with_hooks(ws, Default::default())
    }

    /// `hooks`: commands from the per-PC local config (never from the repository).
    pub fn with_hooks(ws: Arc<Workspace>, hooks: crate::config::HooksConfig) -> Self {
        Seogo {
            ws,
            hooks,
            tool_router: Self::tool_router(),
            log: None,
            via: "stdio",
            client: None,
            source: "mcp",
            accept: crate::accept::LIMIT,
            forward: None,
            rooms: Default::default(),
        }
    }

    /// Log every tool call to `log` (servers and `seogo call` do; tests choose).
    pub fn with_log(mut self, log: Option<Arc<crate::calllog::CallLog>>) -> Self {
        self.log = log;
        self
    }

    /// Another limit than [`crate::accept::LIMIT`] (tests).
    pub fn with_accept_limit(mut self, limit: std::time::Duration) -> Self {
        self.accept = limit;
        self
    }

    /// Hand calls to the HTTP server of the workspace while one runs.
    fn forwarding(mut self, on: bool) -> Self {
        self.forward = on.then(Default::default);
        self
    }

    /// Whether `tool` writes; None when this seogo has no such tool.
    pub fn writes(tool: &str) -> Option<bool> {
        Some(Self::tool_router().get(tool)?.annotations.as_ref().and_then(|a| a.read_only_hint) != Some(true))
    }

    /// Whether this seogo has `tool` and every one of these arguments.
    pub fn knows(tool: &str, args: &Map<String, Value>) -> bool {
        let router = Self::tool_router();
        let Some(t) = router.get(tool) else { return false };
        let known = t.input_schema.get("properties").and_then(Value::as_object);
        args.keys().all(|k| known.is_some_and(|p| p.contains_key(k)))
    }

    fn transport(&self) -> &'static str {
        self.via
    }

    /// Every tool this seogo serves (before any role hides some), sorted.
    /// The one source of the current tool names (see `agents`).
    pub fn tool_names() -> Vec<String> {
        let mut names: Vec<String> =
            Self::tool_router().list_all().into_iter().map(|t| t.name.to_string()).filter(|n| !UNLISTED.contains(&n.as_str())).collect();
        names.sort();
        names
    }

    /// Reads need the "read" group in the caller's role: the role of the room
    /// the connection is bound to, or the default role.
    fn read(&self, node_type: Option<&str>) -> Result<(), String> {
        let who = READ_WHO.with(|w| w.borrow().clone()).unwrap_or_default();
        self.auth("read", node_type, &who, false).map(|_| ())
    }

    /// Say in the answer of a call that often comes first how a room is
    /// prepared. Reads the config at most: before the files are loaded it
    /// decides alone, as for the server instructions.
    fn add_prepare(&self, v: &mut Value) {
        let room = READ_WHO.with(|w| w.borrow().clone()).and_then(|w| w.room);
        let text = match self.ws.loaded() {
            Some(Ok(s)) => crate::persona::prepare(&s.cfg, Some(&s.graph), room.as_deref()),
            _ => self.ws.config().ok().and_then(|cfg| crate::persona::prepare(&cfg, None, room.as_deref())),
        };
        if let Some(p) = text {
            v["prepare"] = json!(p);
        }
    }

    /// The descriptions from before of the files in an answer.
    fn add_history(&self, v: &mut Value) -> Result<(), String> {
        let cfg = self.ws.config()?;
        let (Some(rc), Some(files)) = (&cfg.resources, v["resources"].as_array_mut()) else { return Ok(()) };
        let id = |f: &Value| f.get("id").or_else(|| f["registered"].get("id")).and_then(Value::as_str).map(String::from);
        let before = pictures::history(&self.ws, rc, &files.iter().filter_map(id).collect())?;
        for f in files.iter_mut().filter(|f| f.is_object()) {
            if let Some(list) = id(f).and_then(|id| before.get(&id)) {
                f["descriptions"] = list.clone();
            }
        }
        Ok(())
    }

    fn auth(&self, group: &str, node_type: Option<&str>, who: &Who, write: bool) -> Result<Caller, String> {
        let cfg = self.ws.config().map_err(crate::store::unreadable)?;
        perms::authorize(
            &cfg,
            &perms::Request { group, node_type, room: who.room.as_deref(), room_token: who.room_token.as_deref(), actor: who.actor.as_deref(), write },
        )
    }

    fn node_type_of(&self, id: &str, ty: Option<&str>) -> Result<String, String> {
        crate::accept::op(&self.ws, || {
            let s = self.ws.snapshot()?;
            let types: Vec<String> = ty.map(|t| vec![t.to_string()]).unwrap_or_default();
            let i = crate::bundle::resolve_exact(&s.graph, id, &types).or_else(|e| write::current_records(&self.ws, &s.cfg).and(Err(e)))?;
            Ok(s.graph.nodes[i].ty.clone())
        })
    }

    /// on_change hook after a successful write.
    fn changed(&self, caller: &Caller, tool: &str, detail: &Value, answer: &Value) {
        if self.hooks.on_change.is_empty() {
            return;
        }
        let mut v = json!({"tool": tool, "room": caller.room, "actor": caller.actor, "detail": detail});
        if tool == "resource_register" {
            v["resources"] = write::registered(&self.ws, answer);
        }
        let (root, argv) = (self.ws.root.clone(), self.hooks.on_change.clone());
        let run = move || crate::schedule::spawn_hook(&root, argv, "SEOGO_CHANGE", v.to_string());
        // a hook looks at the files: it has to wait for them
        match (self.ws.saver(), answer["op"].as_str()) {
            (Some(s), Some(op)) => s.when_saved(op, run),
            _ => run(),
        }
    }

    fn wrote(&self, caller: &Caller, tool: &str, diff: bool, v: Result<Value, String>) -> Result<String, String> {
        let v = v.map_err(fail)?;
        if v["ok"] == true {
            self.changed(caller, tool, &v["changed"], &v);
        }
        ok(dry_view(v, diff))
    }

    fn opts<'a>(c: &'a Caller, tool: &'a str, dry_run: bool, confirm: &'a Option<String>, date: &'a Option<String>) -> write::Opts<'a> {
        write::Opts { caller: c, tool, dry_run, confirm: confirm.as_deref(), date: date.as_deref() }
    }

    /// The identity a connection is bound to: X-Seogo-Room-Token (and
    /// optionally X-Seogo-Room) headers first, then `room_token` (and `room`)
    /// in the connection URL's query. None for stdio and unbound connections.
    fn bound_identity(&self, ext: &rmcp::model::Extensions) -> Result<Option<(String, String)>, String> {
        let Some(parts) = ext.get::<axum::http::request::Parts>() else { return Ok(None) };
        let header = |k: &str| parts.headers.get(k).and_then(|v| v.to_str().ok()).map(String::from);
        let query: std::collections::HashMap<String, String> =
            axum::extract::Query::<std::collections::HashMap<String, String>>::try_from_uri(&parts.uri).map(|q| q.0).unwrap_or_default();
        let (token, room) = match header("x-seogo-room-token") {
            Some(t) => (Some(t), header("x-seogo-room")),
            None => (query.get("room_token").cloned(), query.get("room").cloned().or_else(|| header("x-seogo-room"))),
        };
        let Some(token) = token else {
            return match room {
                Some(_) => Err("a bound room needs its token too (X-Seogo-Room-Token or room_token in the URL)".into()),
                None => Ok(None),
            };
        };
        let cfg = self.ws.config()?;
        let tokens = perms::room_tokens(&cfg)?;
        let Some(r) = tokens.get(&token) else { return Err("the connection's room token is not known".into()) };
        if let Some(x) = room
            && &x != r
        {
            return Err(format!("the connection's room {x:?} does not match its token"));
        }
        Ok(Some((r.clone(), token)))
    }

    /// Tools this workspace and caller can use (others are hidden).
    fn visible(&self, name: &str, bound_role: Option<&str>) -> bool {
        let Ok(cfg) = self.ws.config() else { return true };
        let write_tool = self.tool_router.get(name).and_then(|t| t.annotations.as_ref()).and_then(|a| a.read_only_hint) != Some(true);
        let family = name.split('_').next().unwrap_or("");
        let configured = match family {
            "memory" => cfg.memory.as_ref().is_some_and(|m| !write_tool || !m.read_only),
            "resource" => cfg.resources.is_some() && (!write_tool || cfg.write.enabled),
            "wiki" => cfg.wiki.as_ref().is_some_and(|w| !write_tool || (w.any_writable() && cfg.write.enabled)),
            "node" => !write_tool || cfg.write.enabled,
            // where every answered write is in the files there is nothing to save
            _ if name == crate::saver::FLUSH => self.ws.saver().is_some() || self.ws.starts_later().is_some(),
            _ if name == crate::undo::TOOL => cfg.write.enabled || cfg.memory.as_ref().is_some_and(|m| !m.read_only),
            // listed only where some role may use it
            "workspace" => !write_tool || (cfg.write.enabled && cfg.permissions.roles.iter().any(|r| r.groups.iter().any(|g| g == perms::WORKSPACE))),
            "file" => cfg.files.as_ref().is_some_and(|f| !f.roots.is_empty()),
            _ if name == crate::resolve::TOOL => {
                self.ws.saver().is_some() || self.ws.starts_later().is_some() || !crate::saver::conflicts(&self.ws.root).is_empty()
            }
            _ => true,
        };
        if !configured {
            return false;
        }
        if write_tool
            && ![crate::saver::FLUSH, crate::resolve::TOOL].contains(&name)
            && let Some(role) = bound_role
        {
            let group = perms::write_group(name);
            if name == crate::undo::TOOL {
                return cfg.permissions.roles.iter().find(|r| r.name == role).is_some_and(|r| r.groups.iter().any(|g| g != "read"));
            }
            return cfg.permissions.roles.iter().find(|r| r.name == role).is_some_and(|r| r.groups.iter().any(|g| g == group));
        }
        true
    }

    fn bound_role(&self, ext: &rmcp::model::Extensions) -> Option<String> {
        let (room, _) = self.bound_identity(ext).ok()??;
        let cfg = self.ws.config().ok()?;
        Some(cfg.permissions.rooms.iter().find(|g| g.room == room).map(|g| g.role.clone()).unwrap_or(cfg.permissions.default_role.clone()))
    }
}

#[tool_router]
impl Seogo {
    #[tool(
        description = "Node types with counts and fields, relations and bundles. Start here.",
        annotations(read_only_hint = true, idempotent_hint = true, open_world_hint = false)
    )]
    fn workspace_types(&self, Parameters(_r): Parameters<Empty>) -> Result<String, String> {
        self.read(None).map_err(fail)?;
        ok(tools::list_types(&self.ws).map_err(fail)?)
    }

    #[tool(
        description = "Cheap liveness check: answers without loading the workspace. Call at session start; if it fails or times out, read the files directly.",
        annotations(read_only_hint = true, idempotent_hint = true, open_world_hint = false)
    )]
    fn workspace_ping(&self, Parameters(_r): Parameters<Empty>) -> Result<String, String> {
        let mut v = json!({"ok": true, "seogo": crate::util::version(), "time": crate::util::now_rfc3339()});
        self.add_prepare(&mut v);
        ok(v)
    }

    #[tool(
        description = "Load everything and run all consistency checks.",
        annotations(read_only_hint = true, idempotent_hint = true, open_world_hint = false)
    )]
    fn workspace_check(&self, Parameters(_r): Parameters<Empty>) -> Result<String, String> {
        self.read(None).map_err(fail)?;
        let mut v = tools::check(&self.ws).map_err(fail)?;
        crate::summary::note_check(&self.ws.root, &v);
        self.add_prepare(&mut v);
        ok(v)
    }

    #[tool(
        description = "What this workspace is and how to use and change it with the user, step by step: what comes next, or a topic such as the interview of a new workspace, the world, people, rooms, rules, memory, pictures of people, the keeper, connecting agents, a side panel with the people, committing. Call it before you answer when the user asks what seogo is, wants to set up or change something, wants somebody new, or says \"let's do the interview\". Changes nothing.",
        annotations(read_only_hint = true, idempotent_hint = true, open_world_hint = false)
    )]
    fn workspace_guide(&self, Parameters(r): Parameters<GuideReq>) -> Result<String, String> {
        self.read(None).map_err(fail)?;
        crate::guide::guide(&self.ws, r.topic.as_deref(), r.lang.as_deref()).map_err(fail)
    }

    #[tool(
        description = "Get one node (id) with fields, relations and default docs, or several (ids, or type + filter). `fields` returns only those fields. Large answers are cut at max_bytes with a next hint.",
        annotations(read_only_hint = true, idempotent_hint = true, open_world_hint = false)
    )]
    fn node_get(&self, Parameters(r): Parameters<NodeGetReq>) -> Result<String, String> {
        self.read(r.ty.as_deref()).map_err(fail)?;
        let max = r.max_bytes.unwrap_or(DEFAULT_MAX_BYTES);
        let offset = r.offset.unwrap_or(0);
        if let Some(id) = &r.id {
            if !r.ids.is_empty() || r.filter.is_some() {
                return Err(fail("give id, or ids, or type with filter".into()));
            }
            let mut v = tools::get(&self.ws, id, r.ty.as_deref(), &r.fields, &r.docs).map_err(fail_lookup)?;
            // doc texts within max_bytes; one doc can be read on from an offset
            if let Some(texts) = v.get("text").and_then(Value::as_object).cloned() {
                let single = texts.len() == 1;
                let mut shell = v.clone();
                shell["text"] = json!({});
                let mut budget = if max == 0 { usize::MAX } else { max.saturating_sub(serde_json::to_string(&shell).unwrap().len() + 200) };
                let mut cut = Map::new();
                let mut out = Map::new();
                for (name, t) in texts {
                    let t = t.as_str().unwrap_or("");
                    if budget == 0 && !t.is_empty() {
                        // no room left: this doc is read on its own
                        cut.insert(name.clone(), json!({"offset": 0, "bytes": t.len(), "hint": format!("node_get with id, docs=[\"{name}\"] and offset=0")}));
                        out.insert(name, json!(""));
                        continue;
                    }
                    let (part, next) = text_part(t, if single { offset } else { 0 }, budget.max(1));
                    budget = budget.saturating_sub(part.len());
                    if let Some(n) = next {
                        cut.insert(name.clone(), json!({"offset": n, "bytes": t.len(), "hint": format!("node_get with id, docs=[\"{name}\"] and offset={n}")}));
                    }
                    out.insert(name, json!(part));
                }
                v["text"] = Value::Object(out);
                if !cut.is_empty() {
                    v["truncated"] = json!(true);
                    v["next"] = Value::Object(cut);
                }
            }
            return ok(v);
        }
        let limit = lim(r.limit, 50).map_err(fail)?;
        let v = tools::get_many(&self.ws, &r.ids, r.ty.as_deref(), r.filter.as_ref(), &r.fields, &r.docs, offset.saturating_add(limit).saturating_add(1))
            .map_err(fail_lookup)?;
        ok(page_list(v, "nodes", offset, limit, max, "node_get"))
    }

    #[tool(
        description = "Find files in the open folders by name, or every line in them with a text (to look something up). `total` counts all hits; `skipped` names open files that were not looked at. Links and closed names are not mentioned.",
        annotations(read_only_hint = true, idempotent_hint = true, open_world_hint = false)
    )]
    fn file_find(&self, Parameters(r): Parameters<files::FileFindReq>) -> Result<String, String> {
        self.read(None).map_err(fail)?;
        ok(files::find(&self.ws, &r, DEFAULT_MAX_BYTES, files::FIND_TIME).map_err(|e| e.to_string())?)
    }

    #[tool(
        description = "Read workspace files by path (to look something up; to edit a file, read it with your own tool): whole, some lines, one section, or the headings. Long texts come in parts.",
        annotations(read_only_hint = true, idempotent_hint = true, open_world_hint = false)
    )]
    fn file_read(&self, Parameters(r): Parameters<files::FileReadReq>) -> Result<String, String> {
        self.read(None).map_err(fail)?;
        ok(files::read(&self.ws, &r, DEFAULT_MAX_BYTES).map_err(|e| e.to_string())?)
    }

    #[tool(description = "Nodes of a type matching a filter.", annotations(read_only_hint = true, idempotent_hint = true, open_world_hint = false))]
    fn node_query(&self, Parameters(r): Parameters<NodeQueryReq>) -> Result<String, String> {
        self.read(Some(&r.ty)).map_err(fail)?;
        let (offset, limit) = (r.offset.unwrap_or(0), lim(r.limit, 100).map_err(fail)?);
        let v = tools::query(&self.ws, &r.ty, r.filter.as_ref(), &r.fields, offset.saturating_add(limit).saturating_add(1)).map_err(fail)?;
        unlisted(page_list(v, "nodes", offset, limit, r.max_bytes.unwrap_or(DEFAULT_MAX_BYTES), "node_query"), "node_query")
    }

    #[tool(
        description = "Full-text search over all docs (every term must match); passages with line numbers.",
        annotations(read_only_hint = true, idempotent_hint = true, open_world_hint = false)
    )]
    fn node_search(&self, Parameters(r): Parameters<NodeSearchReq>) -> Result<String, String> {
        self.read(r.ty.as_deref()).map_err(fail)?;
        let (offset, limit) = (r.offset.unwrap_or(0), lim(r.limit, 10).map_err(fail)?);
        let v = tools::search(&self.ws, &r.text, r.ty.as_deref(), r.filter.as_ref(), offset.saturating_add(limit).saturating_add(1)).map_err(fail)?;
        ok(page_list(v, "hits", offset, limit, r.max_bytes.unwrap_or(DEFAULT_MAX_BYTES), "node_search"))
    }

    #[tool(
        description = "Nodes related to a node (both directions), optionally one relation, a depth and only nodes of related_type.",
        annotations(read_only_hint = true, idempotent_hint = true, open_world_hint = false)
    )]
    fn node_related(&self, Parameters(r): Parameters<NodeRelatedReq>) -> Result<String, String> {
        self.read(None).map_err(fail)?;
        let v = tools::related_of_type(&self.ws, &r.id, r.ty.as_deref(), r.relation.as_deref(), r.depth.unwrap_or(1), r.related_type.as_deref())
            .map_err(fail_lookup)?;
        ok(page_list(v, "related", r.offset.unwrap_or(0), lim(r.limit, 200).map_err(fail)?, r.max_bytes.unwrap_or(DEFAULT_MAX_BYTES), "node_related"))
    }

    #[tool(
        description = "Everything a room or session needs, as one text instead of reading files: call it to prepare the room, and again with ids before you write as someone whose texts you do not have (the card names that call). Parts of at most max_bytes (default 40000) end with a hint for the next offset; mode=\"toc\" lists the sections to load only the needed ones; recent_memories=N keeps the latest N memories per member. Pass the message you answer as `for`: seogo finds who speaks.",
        annotations(read_only_hint = true, idempotent_hint = true, open_world_hint = false)
    )]
    fn context_bundle(&self, Parameters(r): Parameters<ContextBundleReq>) -> Result<String, String> {
        self.read(None).map_err(fail)?;
        let req = crate::bundle::Request {
            name: &r.name,
            target: &r.id,
            people: &r.ids,
            include: &r.include,
            recent_memories: r.recent_memories,
            have: r.have.as_deref().unwrap_or_default(),
            brief: r.have.as_ref().is_none_or(|h| !h.is_empty()),
            ..Default::default()
        };
        let ask = crate::speaker::Ask { message: r.message.as_deref(), pick: r.pick };
        if r.mode.as_deref() == Some("size") {
            if ask.message.is_some() || ask.pick.is_some() {
                return Err(fail("mode \"size\" takes ids, not for or pick".into()));
            }
            return ok(tools::bundle_sizes(&self.ws, &r.name, Some(&r.id), &req).map_err(fail)?);
        }
        let c = tools::bundle_chosen(&self.ws, &req, &ask).map_err(fail)?;
        // another call could choose other people: what comes next names these
        if c.ids.is_some() && r.offset.is_some_and(|o| o > 0) {
            return Err(fail("an offset does not go with for or pick: give the ids that the first part names, and the same offset".into()));
        }
        let same = match c.ids.as_deref() {
            None => "the same arguments".to_string(),
            Some([]) => "the same arguments but without for".to_string(),
            Some(ids) => format!("the same arguments but with ids={} instead of for and pick,", json!(ids)),
        };
        match r.mode.as_deref().unwrap_or("full") {
            "toc" => ok(
                json!({"bytes": c.steady.len(), "sections": sections(&c.steady), "hint": format!("call context_bundle with {same} and offset and max_bytes to load a section")}),
            ),
            "full" => {
                let max = r.max_bytes.unwrap_or(DEFAULT_MAX_BYTES);
                // the card comes whole: only behind it the two texts are the same
                let max = if max == 0 { 0 } else { max.max(c.card) };
                let (part, next) = text_part(&c.text, r.offset.unwrap_or(0), max);
                let names: String = crate::names::noted().iter().map(|n| format!("\n<!-- seogo: {} -->\n", n.replace("--", "-"))).collect();
                let text = match next.map(|n| c.steady_offset(n)) {
                    None => part.to_string(),
                    Some(n) => format!(
                        "{part}\n<!-- seogo: truncated at byte {n} of {}. Call context_bundle again with {same} and offset={n} for the rest, or mode=\"toc\". -->\n",
                        c.steady.len()
                    ),
                };
                Ok(text + &names)
            }
            m => Err(fail(format!("mode must be \"full\", \"toc\" or \"size\", not {m:?}"))),
        }
    }

    #[tool(
        description = "Put answered writes that still wait into the files now. Only needed before something else reads the files; tools see every answered write.",
        annotations(read_only_hint = false, destructive_hint = false, idempotent_hint = true, open_world_hint = false)
    )]
    fn workspace_flush(&self, Parameters(r): Parameters<FlushReq>) -> Result<String, String> {
        // whoever may write anything
        let may = |g: &str| self.auth(g, None, &r.who(), !r.dry_run);
        ["resource", "wiki", "persona"].into_iter().find_map(|g| may(g).ok()).map_or_else(|| may("memory"), Ok).map_err(fail)?;
        if r.dry_run {
            return ok(crate::saver::for_agent(self.ws.saver().map_or(Value::Null, |s| s.status(&self.ws.root))));
        }
        crate::accept::begin().map_err(fail)?;
        ok(crate::saver::for_agent(crate::saver::flush_here(&self.ws, crate::saver::PATIENCE, false, None)))
    }

    #[tool(
        description = "Answered writes that are not in the files, because someone else changed the same lines meanwhile. Without op: the list. With op: its texts (base: what it started from, seogo: what it wanted, person: what the file said). keep settles it: person leaves the file, seogo writes the kept text, text writes `text` (both put together).",
        annotations(read_only_hint = false, destructive_hint = true, open_world_hint = false)
    )]
    fn write_resolve(&self, Parameters(r): Parameters<WriteResolveReq>) -> Result<String, String> {
        // whoever may only write memory can look, and leave a file as it is
        let write = !matches!(r.keep.as_deref(), None | Some("person"));
        let c = self.auth("wiki", None, &r.who(), true).or_else(|e| if write { Err(e) } else { self.auth("memory", None, &r.who(), true) }).map_err(fail)?;
        let o = wiki::WriteOpts { caller: &c, dry_run: r.dry_run, confirm: r.confirm.as_deref() };
        self.wrote(&c, "write_resolve", r.diff, crate::resolve::resolve(&self.ws, r.op.as_deref(), r.keep.as_deref(), r.text.as_deref(), &o))
    }

    #[tool(
        description = "Undo one write of any tool with a new write: texts and values go back, what it made is archived. Refused, and nothing changed, when somebody changed the same thing since. Without id (room, room_token and actor are needed): the last writes of this room and whether each can be undone. An undo can be undone too.",
        annotations(read_only_hint = false, destructive_hint = true, open_world_hint = false)
    )]
    fn workspace_undo(&self, Parameters(r): Parameters<UndoReq>) -> Result<String, String> {
        let who = r.who();
        let Some(id) = r.id.as_deref() else {
            // whoever may write anything sees what this room wrote with it
            let mut c = self.auth("memory", None, &who, true);
            for g in ["wiki", "resource", "persona"] {
                c = c.or_else(|_| self.auth(g, None, &who, true));
            }
            let room = c.map_err(fail)?.room;
            return ok(crate::undo::recent(&self.ws, &room, |g, t| self.auth(g, t, &who, true).is_ok()).map_err(fail)?);
        };
        // the same permission as the write itself
        let mut c = None;
        for (group, ty) in crate::undo::needs(&self.ws, id).map_err(fail)? {
            c = Some(self.auth(&group, ty.as_deref(), &who, true).map_err(fail)?);
        }
        let c = c.ok_or_else(|| fail(format!("cannot undo {id}: its record is damaged; nothing was changed")))?;
        let o = wiki::WriteOpts { caller: &c, dry_run: r.dry_run, confirm: r.confirm.as_deref() };
        self.wrote(&c, crate::undo::TOOL, r.diff, crate::undo::undo(&self.ws, id, &o))
    }

    #[tool(
        description = "Add one dated fact to a node's memory (idempotent).",
        annotations(read_only_hint = false, destructive_hint = false, idempotent_hint = true, open_world_hint = false)
    )]
    fn memory_add(&self, Parameters(r): Parameters<MemoryAddReq>) -> Result<String, String> {
        let c = self.auth("memory", None, &r.who(), !r.dry_run).map_err(fail)?;
        let src = format!("{}:{}:{}", self.source, c.room, c.actor);
        let v = tools::memory_add(
            &self.ws,
            tools::NewMemory {
                owner: &r.id,
                text: &r.text,
                tags: &r.tags,
                date: r.date.as_deref(),
                expires: r.expires.as_deref(),
                source: &src,
                dry_run: r.dry_run,
                caller: Some(&c),
            },
        )
        .map_err(fail)?;
        if !r.dry_run && v.get("duplicate").is_none() {
            self.changed(&c, "memory_add", &json!([v["item"]["owner"]]), &v);
        }
        ok(v)
    }

    #[tool(
        description = "Correct a memory entry (append mode keeps the old one archived).",
        annotations(read_only_hint = false, destructive_hint = false, open_world_hint = false)
    )]
    fn memory_update(&self, Parameters(r): Parameters<MemoryUpdateReq>) -> Result<String, String> {
        let c = self.auth("memory", None, &r.who(), !r.dry_run).map_err(fail)?;
        let v = tools::memory_update(&self.ws, &r.id, &r.text, r.dry_run, Some(&c)).map_err(fail)?;
        if !r.dry_run {
            self.changed(&c, "memory_update", &json!([v["item"]["owner"]]), &v);
        }
        ok(v)
    }

    #[tool(
        description = "Archive a memory entry with a reason. purge=true deletes one of a private owner for good (asks first).",
        annotations(read_only_hint = false, destructive_hint = true, open_world_hint = false)
    )]
    fn memory_forget(&self, Parameters(r): Parameters<MemoryForgetReq>) -> Result<String, String> {
        let c = self.auth("memory", None, &r.who(), !r.dry_run).map_err(fail)?;
        if r.purge {
            let v = tools::memory_purge(&self.ws, &r.id, r.dry_run, r.confirm.as_deref(), Some(&c)).map_err(fail)?;
            if v["owner"].is_string() {
                self.changed(&c, "memory_forget", &json!([v["owner"]]), &v);
            }
            return ok(v);
        }
        let v = tools::memory_forget(&self.ws, &r.id, &r.reason, r.dry_run, Some(&c)).map_err(fail)?;
        if !r.dry_run {
            self.changed(&c, "memory_forget", &json!([v["archived"]["owner"]]), &v);
        }
        ok(v)
    }

    #[tool(
        description = "Memory entries (active by default) of one owner or all, oldest first.",
        annotations(read_only_hint = true, idempotent_hint = true, open_world_hint = false)
    )]
    fn memory_list(&self, Parameters(r): Parameters<MemoryListReq>) -> Result<String, String> {
        self.read(None).map_err(fail)?;
        let f = ListFilter { status: r.status.clone(), tag: r.tag.clone(), since: r.since.clone() };
        let v = tools::memory_list(&self.ws, r.id.as_deref(), &f).map_err(fail)?;
        ok(page_list(v, "items", r.offset.unwrap_or(0), lim(r.limit, 200).map_err(fail)?, r.max_bytes.unwrap_or(DEFAULT_MAX_BYTES), "memory_list"))
    }

    #[tool(
        description = "Search memory entries for all words of text. When none has them all, similar entries come instead, marked `similar: true`.",
        annotations(read_only_hint = true, idempotent_hint = true, open_world_hint = false)
    )]
    fn memory_search(&self, Parameters(r): Parameters<MemorySearchReq>) -> Result<String, String> {
        self.read(None).map_err(fail)?;
        let v = tools::memory_search(&self.ws, &r.text, r.id.as_deref(), r.include_archived).map_err(fail)?;
        ok(page_list(v, "items", r.offset.unwrap_or(0), lim(r.limit, 50).map_err(fail)?, r.max_bytes.unwrap_or(DEFAULT_MAX_BYTES), "memory_search"))
    }

    #[tool(
        description = "Create a node (e.g. hire a persona): appends to the event log and creates its folder from templates. Use dry_run first.",
        annotations(read_only_hint = false, destructive_hint = false, open_world_hint = false)
    )]
    fn node_create(&self, Parameters(r): Parameters<NodeCreateReq>) -> Result<String, String> {
        let c = self.auth("persona", Some(&r.ty), &r.who(), true).map_err(fail)?;
        let o = Self::opts(&c, "node_create", r.dry_run, &r.confirm, &r.date);
        let made = write::node_create(&self.ws, &r.ty, r.fields, r.docs, &o).map(|mut v| {
            if v["ok"] == true
                && !r.dry_run
                && let Some(next) = v["id"].as_str().and_then(|id| crate::connect::chat_for(&self.ws, id))
            {
                v["next"] = json!(next);
            }
            v
        });
        self.wrote(&c, "node_create", r.diff, made)
    }

    #[tool(
        description = "Change some fields (through the event log) and/or writable docs of a node; replace=true replaces every field (gated when configured). The target must be an exact id or alias.",
        annotations(read_only_hint = false, destructive_hint = true, open_world_hint = false)
    )]
    fn node_update(&self, Parameters(r): Parameters<NodeUpdateReq>) -> Result<String, String> {
        let ty = self.node_type_of(&r.id, r.ty.as_deref()).map_err(fail)?;
        let c = self.auth("persona", Some(&ty), &r.who(), true).map_err(fail)?;
        let tool = "node_update";
        let o = Self::opts(&c, tool, r.dry_run, &r.confirm, &r.date);
        let renames = !r.replace && crate::rename::is_name(&self.ws, &ty, r.fields.keys());
        let v = if r.replace {
            write::node_replace(&self.ws, &r.id, Some(&ty), r.fields, r.docs, &o)
        } else {
            write::node_update(&self.ws, &r.id, Some(&ty), r.fields, r.docs, &o)
        };
        let v = v.map(|mut v| {
            if renames {
                v["rename_hint"] = json!("only this field changes. node_rename changes the name in the folder, the photos, the texts and the memories too");
            }
            v
        });
        self.wrote(&c, tool, r.diff, v)
    }

    #[tool(
        description = "Give people, rooms or other nodes another name everywhere: fields, folder, photos and files named after them, texts, registry and memories; the id stays. Nothing is written before `confirm`. First call: id, name and slug; the answer lists every word that is part of the name and what is still open. Show the user those words and places, then call with all of `words` and, for the numbered places, `choose`. That answer has the code; ask once, then call the same with `confirm`.",
        annotations(read_only_hint = false, destructive_hint = true, open_world_hint = false)
    )]
    fn node_rename(&self, Parameters(r): Parameters<NodeRenameReq>) -> Result<String, String> {
        let who = r.who();
        let mut c = None;
        for x in &r.changes {
            let ty = self.node_type_of(&x.id, x.ty.as_deref()).map_err(fail)?;
            c = Some(self.auth("persona", Some(&ty), &who, true).map_err(fail)?);
        }
        let c = c.ok_or_else(|| fail("changes needs at least one entry with id and what is to change".into()))?;
        let tool = crate::rename::TOOL;
        let o = Self::opts(&c, tool, r.dry_run, &r.confirm, &None);
        let req = crate::rename::Req {
            changes: r.changes,
            choose: r.choose,
            skip: r.skip,
            past: r.past,
            scope: r.scope,
            old_pcs: r.old_pcs,
            offset: r.offset.unwrap_or(0),
        };
        let may = |g: &str, t: Option<&str>| self.auth(g, t, &who, true).map(|_| ());
        let mut v = crate::rename::rename(&self.ws, &req, &may, &o).map_err(fail)?;
        if v["ok"] == true {
            self.changed(&c, tool, &v["changed"], &v);
        }
        crate::rename::shorten(&mut v);
        ok(dry_view(v, r.diff))
    }

    #[tool(
        description = "End (archive) a node, e.g. a departure. Files stay. purge=true really deletes (only where allowed, always gated).",
        annotations(read_only_hint = false, destructive_hint = true, open_world_hint = false)
    )]
    fn node_end(&self, Parameters(r): Parameters<NodeEndReq>) -> Result<String, String> {
        let ty = self.node_type_of(&r.id, r.ty.as_deref()).map_err(fail)?;
        let c = self.auth("persona", Some(&ty), &r.who(), true).map_err(fail)?;
        let o = Self::opts(&c, "node_end", r.dry_run, &r.confirm, &r.date);
        self.wrote(&c, "node_end", r.diff, write::node_delete(&self.ws, &r.id, Some(&ty), &r.reason, r.purge, &o))
    }

    #[tool(
        description = "Hand over the job of the keeper: the person who answers questions about this workspace and changes it for the user. Changes only `[persona] keeper` in seogo.toml. Use dry_run first and show the user who hands over to whom.",
        annotations(read_only_hint = false, destructive_hint = false, open_world_hint = false)
    )]
    fn workspace_keeper(&self, Parameters(r): Parameters<KeeperReq>) -> Result<String, String> {
        let c = self.auth(perms::WORKSPACE, None, &r.who(), true).map_err(fail)?;
        let o = Self::opts(&c, crate::keeper::TOOL, r.dry_run, &r.confirm, &None);
        self.wrote(&c, crate::keeper::TOOL, r.diff, crate::keeper::set(&self.ws, &r.id, &o))
    }

    #[tool(
        description = "Reopen an ended node with the same id (e.g. rehire).",
        annotations(read_only_hint = false, destructive_hint = false, open_world_hint = false)
    )]
    fn node_restore(&self, Parameters(r): Parameters<NodeRestoreReq>) -> Result<String, String> {
        let ty = self.node_type_of(&r.id, r.ty.as_deref()).map_err(fail)?;
        let c = self.auth("persona", Some(&ty), &r.who(), true).map_err(fail)?;
        let o = Self::opts(&c, "node_restore", r.dry_run, &r.confirm, &r.date);
        self.wrote(&c, "node_restore", r.diff, write::node_restore(&self.ws, &r.id, Some(&ty), r.fields, &o))
    }

    #[tool(
        description = "Put a node to sleep (dormant persona): it stays on file but does not take part.",
        annotations(read_only_hint = false, destructive_hint = false, open_world_hint = false)
    )]
    fn node_suspend(&self, Parameters(r): Parameters<NodeSuspendReq>) -> Result<String, String> {
        let ty = self.node_type_of(&r.id, r.ty.as_deref()).map_err(fail)?;
        let c = self.auth("persona", Some(&ty), &r.who(), true).map_err(fail)?;
        let o = Self::opts(&c, "node_suspend", r.dry_run, &r.confirm, &r.date);
        self.wrote(&c, "node_suspend", r.diff, write::node_suspend(&self.ws, &r.id, Some(&ty), &r.reason, false, &o))
    }

    #[tool(description = "Wake a dormant node.", annotations(read_only_hint = false, destructive_hint = false, open_world_hint = false))]
    fn node_resume(&self, Parameters(r): Parameters<NodeSuspendReq>) -> Result<String, String> {
        let ty = self.node_type_of(&r.id, r.ty.as_deref()).map_err(fail)?;
        let c = self.auth("persona", Some(&ty), &r.who(), true).map_err(fail)?;
        let o = Self::opts(&c, "node_resume", r.dry_run, &r.confirm, &r.date);
        self.wrote(&c, "node_resume", r.diff, write::node_suspend(&self.ws, &r.id, Some(&ty), &r.reason, true, &o))
    }

    #[tool(
        description = "Register a file (image, document ...), or a folder of images or videos, as resources of a node (id = owner). To keep a photo the user gives you: look at it, then source, text and checked=true in one call; the original stays. Before you choose, sort or file pictures of people, call workspace_guide(topic=\"newface\"), or topic=\"photos\" in a chat that cannot run commands or show pictures. Of a `single` kind (e.g. a portrait) the new one takes the place of the one before, which is archived. Files are referenced by path, never returned as binary.",
        annotations(read_only_hint = false, destructive_hint = false, open_world_hint = false)
    )]
    fn resource_register(&self, Parameters(r): Parameters<ResourceRegisterReq>) -> Result<String, String> {
        let c = self.auth("resource", None, &r.who(), true).map_err(fail)?;
        let o = Self::opts(&c, "resource_register", r.dry_run, &r.confirm, &None);
        let many = |from| {
            let m = resources::Many { owner: r.id.as_deref(), kind: &r.kind, from, description: &r.text, fields: &r.fields };
            resources::register_some(
                &self.ws,
                &m,
                resources::Which { media: r.media.as_deref(), preview: r.preview.as_deref(), made: r.made.as_deref() },
                &o,
                resources::READING,
            )
        };
        let keeps = || self.ws.config().is_ok_and(|c| c.resources.as_ref().is_some_and(|rc| rc.kinds.iter().any(|k| k.name == r.kind && k.mode == "link")));
        if r.checked && (r.catalog.is_some() || r.path.as_ref().is_some_and(|p| resources::is_many(&self.ws, p))) {
            return Err(fail("checked is for one picture or video at a time".into()));
        }
        if r.media.is_some() && !(r.catalog.is_some() || r.path.as_ref().is_some_and(|p| resources::is_many(&self.ws, p))) {
            return Err(fail("media is for a folder or a pattern as path".into()));
        }
        if !r.face.is_empty() && (r.catalog.is_some() || !r.pictures.is_empty() || r.path.as_ref().is_some_and(|p| resources::is_many(&self.ws, p))) {
            return Err(fail("face is for one picture at a time; in `pictures` each has its own".into()));
        }
        let own = (!r.face.is_empty()).then_some(&r.face[..]);
        if r.preview.is_some() && !r.pictures.is_empty() {
            return Err(fail("preview is for one video at a time (source), not for pictures".into()));
        }
        let v = match (&r.catalog, &r.path, &r.source, &r.id) {
            (None, None, None, id) if !r.pictures.is_empty() => {
                let all: Vec<Map<String, Value>> =
                    r.pictures.iter().map(|p| r.fields.iter().chain(&p.fields).map(|(k, v)| (k.clone(), v.clone())).collect()).collect();
                let one = |(p, fields)| -> Option<keep::Picture> {
                    let p: &PictureReq = p;
                    let owner = p.id.as_deref().or(id.as_deref())?;
                    Some(keep::Picture {
                        owner,
                        source: &p.source,
                        name: p.name.as_deref(),
                        description: &p.text,
                        checked: p.checked,
                        fields,
                        preview: None,
                        instead: None,
                        made: p.made.as_deref().or(r.made.as_deref()),
                        face: (!p.face.is_empty()).then_some(&p.face[..]),
                    })
                };
                let pictures: Option<Vec<keep::Picture>> = r.pictures.iter().zip(&all).map(one).collect();
                pictures
                    .ok_or("give the owner as `id`, of each picture or of all".to_string())
                    .and_then(|p| keep::keep(&self.ws, &r.kind, &p, true, &o, resources::READING))
            }
            _ if !r.pictures.is_empty() => Err("pictures: give no path, source or catalog with it".into()),
            (None, None, Some(source), Some(id)) if keeps() => {
                let (name, preview) = (r.name.as_deref(), r.preview.as_deref());
                let p = keep::Picture {
                    owner: id,
                    source,
                    name,
                    description: &r.text,
                    checked: r.checked,
                    fields: &r.fields,
                    preview,
                    instead: None,
                    made: r.made.as_deref(),
                    face: own,
                };
                keep::keep(&self.ws, &r.kind, &[p], false, &o, resources::READING)
            }
            (Some(name), None, None, _) => many(resources::From::Catalog(name)),
            (Some(_), ..) => Err("catalog: give no path and no source with it".into()),
            (None, Some(path), None, _) if resources::is_many(&self.ws, path) => many(resources::From::Files(path)),
            (None, _, _, None) => Err("give the owner as `id`".into()),
            (None, path, source, Some(id)) => {
                let a = write::RegisterArgs { owner: id, kind: &r.kind, path: path.as_deref(), source: source.as_deref(), description: &r.text };
                let also = write::Also { fields: Some(&r.fields), checked: r.checked, preview: r.preview.as_deref(), made: r.made.as_deref(), face: own };
                write::resource_register_as(&self.ws, &a, &also, &o)
            }
        };
        self.wrote(&c, "resource_register", r.diff, v)
    }

    #[tool(
        description = "Change a resource's description (text, or add) or fields, bring an archived one back (status), or replace its copied file. The description says what a picture shows: open the picture, then write with checked=true. When the user says that it is wrong, look again; when it is right after all, do not change it and ask which part they mean.",
        annotations(read_only_hint = false, destructive_hint = true, open_world_hint = false)
    )]
    fn resource_update(&self, Parameters(r): Parameters<ResourceUpdateReq>) -> Result<String, String> {
        let c = self.auth("resource", None, &r.who(), true).map_err(fail)?;
        let o = Self::opts(&c, "resource_update", r.dry_run, &r.confirm, &None);
        let ids: Vec<String> = r.id.iter().chain(&r.ids).cloned().collect();
        let change = resources::Change {
            ids: &ids,
            description: r.text.as_deref(),
            replace_with: r.replace_with.as_deref(),
            fields: &r.fields,
            status: r.status.as_deref(),
            add: r.add.as_deref(),
            checked: r.checked,
            expect_sha: r.expect_sha.as_deref(),
            preview: r.preview.as_deref(),
            made: r.made.as_deref(),
            face: r.face.as_deref(),
        };
        self.wrote(&c, "resource_update", r.diff, write::resource_change(&self.ws, &change, &o))
    }

    #[tool(
        description = "Archive a resource (purge=true deletes a copied file; gated).",
        annotations(read_only_hint = false, destructive_hint = true, open_world_hint = false)
    )]
    fn resource_delete(&self, Parameters(r): Parameters<ResourceDeleteReq>) -> Result<String, String> {
        let c = self.auth("resource", None, &r.who(), true).map_err(fail)?;
        let o = Self::opts(&c, "resource_delete", r.dry_run, &r.confirm, &None);
        self.wrote(&c, "resource_delete", r.diff, write::resource_delete(&self.ws, &r.id, &r.reason, r.purge, &o))
    }

    #[tool(
        description = "Resources (absolute paths, whether the file is on this computer) by owner (id), kind and status; with kind also by their fields (where), by words of their descriptions (text), or some at random (pick). Speak of a picture by its description and do not open the file then; \"show me\" means a line ![](absolute_path) of a picture in your answer (a video: see `next`). Only one with `describe` is to be opened first, see `next` in the answer. When the user wants to sort their pictures of people or go on with that, call workspace_guide(topic=\"photos\") instead.",
        annotations(read_only_hint = true, idempotent_hint = true, open_world_hint = false)
    )]
    fn resource_list(&self, Parameters(r): Parameters<ResourceListReq>) -> Result<String, String> {
        self.read(None).map_err(fail)?;
        let (from, limit) = (r.offset.unwrap_or(0), lim(r.limit, catalog::limit(&r)).map_err(fail)?);
        let mut v = match catalog::of(&self.ws, &r).map_err(fail)? {
            Some(v) => v,
            None => {
                let page = from..from.saturating_add(limit);
                write::resource_page(&self.ws, r.id.as_deref(), r.kind.as_deref(), r.status.as_deref(), page).map_err(fail)?
            }
        };
        if r.history {
            self.add_history(&mut v).map_err(fail)?;
        }
        let who = READ_WHO.with(|w| w.borrow().clone()).unwrap_or_default();
        let rights = pictures::rights(&*self.ws.config()?, who.room.as_deref().zip(who.room_token.as_deref()));
        let next = |v: &Value| pictures::next(&v["resources"], rights);
        // counted with the answer
        if let Some(text) = next(&v) {
            v["next"] = json!(text);
        }
        let mut v = page_list(v, "resources", from, limit, r.max_bytes.unwrap_or(DEFAULT_MAX_BYTES), "resource_list");
        match next(&v) {
            // `next` says there how the list goes on
            Some(text) if v["next"].is_object() => v["next"]["describe"] = json!(text),
            None if v["next"].is_string() => drop(v.as_object_mut().and_then(|o| o.remove("next"))),
            _ => {}
        }
        ok(v)
    }

    #[tool(description = "One resource with hash verification.", annotations(read_only_hint = true, idempotent_hint = true, open_world_hint = false))]
    fn resource_get(&self, Parameters(r): Parameters<IdReq>) -> Result<String, String> {
        self.read(None).map_err(fail)?;
        unlisted(write::resource_get(&self.ws, &r.id).map_err(fail)?, "resource_get")
    }

    #[tool(
        description = "Wiki page with links and backlinks; long pages come in parts (max_bytes, offset).",
        annotations(read_only_hint = true, idempotent_hint = true, open_world_hint = false)
    )]
    fn wiki_page_get(&self, Parameters(r): Parameters<WikiPageGetReq>) -> Result<String, String> {
        self.read(None).map_err(fail)?;
        let mut v = wiki::page_get(&self.ws, &r.id).map_err(fail)?;
        let text = v["text"].as_str().unwrap_or("").to_string();
        let (part, next) = text_part(&text, r.offset.unwrap_or(0), r.max_bytes.unwrap_or(DEFAULT_MAX_BYTES));
        v["text"] = json!(part);
        if let Some(n) = next {
            v["truncated"] = json!(true);
            v["next"] = json!({"offset": n, "bytes": text.len(), "hint": format!("call wiki_page_get again with offset={n}")});
        }
        ok(v)
    }

    #[tool(description = "Wiki pages.", annotations(read_only_hint = true, idempotent_hint = true, open_world_hint = false))]
    fn wiki_page_list(&self, Parameters(r): Parameters<WikiPageListReq>) -> Result<String, String> {
        self.read(None).map_err(fail)?;
        let v = wiki::page_list(&self.ws, r.prefix.as_deref()).map_err(fail)?;
        ok(page_list(v, "pages", r.offset.unwrap_or(0), lim(r.limit, 200).map_err(fail)?, r.max_bytes.unwrap_or(DEFAULT_MAX_BYTES), "wiki_page_list"))
    }

    #[tool(
        description = "Lint the wiki: broken links, orphans, stale pages, contradiction candidates, unsourced numbers.",
        annotations(read_only_hint = true, idempotent_hint = true, open_world_hint = false)
    )]
    fn wiki_lint(&self, Parameters(r): Parameters<WikiLintReq>) -> Result<String, String> {
        self.read(None).map_err(fail)?;
        ok(wiki::lint_ws(&self.ws, lim(r.limit, 50).map_err(fail)?).map_err(fail)?)
    }

    #[tool(description = "Changes seogo made to a wiki page.", annotations(read_only_hint = true, idempotent_hint = true, open_world_hint = false))]
    fn wiki_history(&self, Parameters(r): Parameters<IdReq>) -> Result<String, String> {
        self.read(None).map_err(fail)?;
        ok(wiki::history(&self.ws, &r.id).map_err(fail)?)
    }

    #[tool(
        description = "Store a raw source (text) in the wiki's raw folder, then summarise it into pages.",
        annotations(read_only_hint = false, destructive_hint = false, open_world_hint = false)
    )]
    fn wiki_ingest(&self, Parameters(r): Parameters<WikiIngestReq>) -> Result<String, String> {
        let c = self.auth("wiki", None, &r.who(), true).map_err(fail)?;
        let o = wiki::WriteOpts { caller: &c, dry_run: r.dry_run, confirm: r.confirm.as_deref() };
        self.wrote(&c, "wiki_ingest", r.diff, wiki::ingest(&self.ws, &r.title, &r.text, r.source_url.as_deref(), &o))
    }

    #[tool(
        description = "Create a wiki page with its front matter in one step (index and log are updated). `area` and `dir` choose the folder.",
        annotations(read_only_hint = false, destructive_hint = false, open_world_hint = false)
    )]
    fn wiki_page_create(&self, Parameters(r): Parameters<WikiPageCreateReq>) -> Result<String, String> {
        let c = self.auth("wiki", None, &r.who(), true).map_err(fail)?;
        let o = wiki::WriteOpts { caller: &c, dry_run: r.dry_run, confirm: r.confirm.as_deref() };
        let p = wiki::NewPage {
            title: &r.title,
            body: &r.text,
            slug: r.slug.as_deref(),
            area: r.area.as_deref(),
            dir: r.dir.as_deref(),
            frontmatter: r.frontmatter.as_ref(),
        };
        self.wrote(&c, "wiki_page_create", r.diff, wiki::page_create_with(&self.ws, &p, &o))
    }

    #[tool(
        description = "Replace a wiki page's text, or only its body (body_only keeps the front matter). Give expect_sha from wiki_page_get to refuse a page someone changed meanwhile; `updated` is set to today.",
        annotations(read_only_hint = false, destructive_hint = true, open_world_hint = false)
    )]
    fn wiki_page_update(&self, Parameters(r): Parameters<WikiPageUpdateReq>) -> Result<String, String> {
        let c = self.auth("wiki", None, &r.who(), true).map_err(fail)?;
        let o = wiki::WriteOpts { caller: &c, dry_run: r.dry_run, confirm: r.confirm.as_deref() };
        let e = wiki::PageEdit { text: &r.text, expect_sha: r.expect_sha.as_deref(), body_only: r.body_only, refresh_updated: r.refresh_updated };
        self.wrote(&c, "wiki_page_update", r.diff, wiki::page_update_with(&self.ws, &r.id, &e, &o))
    }

    #[tool(
        description = "Move a wiki page to another folder (`dir` under the page_dir, or `area`), keeping its file name unless `slug` is given. Links to it are rewritten, the index and log are updated, and wiki_history follows the move.",
        annotations(read_only_hint = false, destructive_hint = true, open_world_hint = false)
    )]
    fn wiki_page_move(&self, Parameters(r): Parameters<WikiPageMoveReq>) -> Result<String, String> {
        let c = self.auth("wiki", None, &r.who(), true).map_err(fail)?;
        let o = wiki::WriteOpts { caller: &c, dry_run: r.dry_run, confirm: r.confirm.as_deref() };
        let m = wiki::PageMove { area: r.area.as_deref(), dir: r.dir.as_deref(), slug: r.slug.as_deref(), expect_sha: r.expect_sha.as_deref() };
        self.wrote(&c, "wiki_page_move", r.diff, wiki::page_move(&self.ws, &r.id, &m, &o))
    }

    #[tool(
        description = "Archive a wiki page (kept on disk, removed from the index).",
        annotations(read_only_hint = false, destructive_hint = true, open_world_hint = false)
    )]
    fn wiki_page_archive(&self, Parameters(r): Parameters<WikiPageArchiveReq>) -> Result<String, String> {
        let c = self.auth("wiki", None, &r.who(), true).map_err(fail)?;
        let o = wiki::WriteOpts { caller: &c, dry_run: r.dry_run, confirm: r.confirm.as_deref() };
        self.wrote(&c, "wiki_page_archive", r.diff, wiki::page_archive(&self.ws, &r.id, &r.reason, &o))
    }
}

/// How long a lookup that found nothing waits for outside changes to be
/// applied before it answers `not_found` anyway (well under the time-outs of
/// MCP clients; most reloads take under a second).
const LOOKUP_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// When the loaded snapshot was read.
fn loaded_at(ws: &Workspace) -> String {
    ws.shown().map(|s| s.loaded_at.clone()).unwrap_or_default()
}

/// After a lookup that found nothing in the snapshot loaded at `before`:
/// apply changes that wait (at most [`LOOKUP_WAIT`]). Returns whether to look
/// again: changes waited, or a reload finished during the lookup.
fn changed_since(ws: &Workspace, before: &str) -> bool {
    let Some(w) = ws.watcher().filter(|w| w.active()) else { return false };
    if w.pending() > 0 {
        crate::calllog::phase("lookup.catch_up", || w.catch_up(LOOKUP_WAIT));
        return true;
    }
    loaded_at(ws) != before
}

fn is_not_found(r: &rmcp::model::CallToolResponse) -> bool {
    matches!(r, rmcp::model::CallToolResponse::Complete(res) if is_not_found_result(res))
}

fn is_not_found_result(res: &rmcp::model::CallToolResult) -> bool {
    res.is_error == Some(true) && res.content.first().and_then(|c| c.as_text()).is_some_and(|t| crate::calllog::error_of(&t.text).0 == "not_found")
}

/// A text of an older state, with the line that says so.
fn stale_text(text: &str, waiting: usize, loaded_at: &str, why: Option<&String>) -> String {
    let why = why.map(|w| format!(" snapshot_error={}", w.replace("--", "- -").replace(['\n', '\r'], " "))).unwrap_or_default();
    format!("{}\n<!-- seogo: snapshot_stale pending_changes={waiting} snapshot_loaded_at={loaded_at}{why} -->\n", text.trim_end())
}

fn stale_hint(waiting: usize) -> String {
    format!(
        "{waiting} file change(s) are not loaded yet, so it may exist: retry in a moment, or run `seogo get` or `seogo bundle ... --direct`, which read the files"
    )
}

/// The steps of one call (filled on the tool's thread, read after it ends).
type PhaseSlot = Arc<std::sync::Mutex<Value>>;

impl Seogo {
    /// A read answered from a snapshot while outside changes wait to be
    /// applied says so: `snapshot_stale`, `pending_changes` (paths seen, some
    /// may change nothing) and `snapshot_loaded_at` in a JSON object, or a
    /// last `<!-- seogo: snapshot_stale ... -->` line in text. So does a
    /// `not_found` error, with a hint to retry; other errors do not depend on
    /// the files and stay as they are. `snapshot_error` says why, when the files
    /// cannot be loaded as they are now.
    fn mark_stale(&self, mut res: rmcp::model::CallToolResult, why: Option<&String>) -> rmcp::model::CallToolResult {
        let n = self.ws.watcher().filter(|w| w.active()).map_or(0, |w| w.pending());
        let failed = res.is_error == Some(true);
        if (n == 0 && why.is_none()) || (failed && !is_not_found_result(&res)) || res.content.len() != 1 {
            return res;
        }
        let Some(t) = res.content[0].as_text() else { return res };
        let loaded_at = loaded_at(&self.ws);
        let text = match serde_json::from_str::<Value>(&t.text) {
            Ok(Value::Object(mut o)) => {
                if failed && let Some(e) = o.get_mut("error") {
                    e["hint"] = json!(why.map_or_else(|| stale_hint(n), |w| format!("it may exist: the files cannot be loaded as they are now ({w})")));
                }
                if let Some(w) = why {
                    o.insert("snapshot_error".into(), json!(w));
                }
                o.insert("snapshot_stale".into(), json!(true));
                o.insert("pending_changes".into(), json!(n));
                o.insert("snapshot_loaded_at".into(), json!(loaded_at));
                Value::Object(o).to_string()
            }
            _ => stale_text(&t.text, n, &loaded_at, why),
        };
        res.content = vec![rmcp::model::ContentBlock::text(text)];
        res
    }

    /// Hand a call to the HTTP server that runs for this workspace, by the rules
    /// of `seogo call`: a write that server does not answer is not done here.
    async fn hand_on(&self, request: &rmcp::model::CallToolRequestParams) -> Handed {
        use crate::client::{self, Reach};
        let Some(f) = self.forward.clone() else { return Handed::Here };
        let tool = request.name.to_string();
        // an unknown tool is this server's error
        let Some(writes) = Self::writes(&tool).filter(|_| self.tool_router.get(&tool).is_some() && self.visible(&tool, None)) else { return Handed::Here };
        let silent = |v| *f.silent.lock().unwrap_or_else(|e| e.into_inner()) = v;
        if !writes && f.silent.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|t| t.elapsed() < Forward::PAUSE) {
            return Handed::Here;
        }
        let mut args = request.arguments.clone().unwrap_or_default();
        if writes && args.get("dry_run") != Some(&json!(true)) && args.get("request_id").is_none_or(Value::is_null) {
            args.insert("request_id".into(), json!(crate::requests::new_id()));
        }
        let wait = if writes { Forward::WRITE } else { Forward::READ };
        #[cfg(debug_assertions)]
        let wait = std::env::var("SEOGO_TEST_FORWARD_SECS").ok().and_then(|s| s.parse().ok()).map_or(wait, std::time::Duration::from_secs);
        let (ws, name, sent_args) = (self.ws.clone(), tool.clone(), args.clone());
        let rooms = self.rooms.rooms(crate::room_news::asked(request));
        let reach = tokio::task::spawn_blocking(move || client::call_about(&ws, &name, &sent_args, client::Caller::Stdio, wait, &rooms)).await;
        let failed = |text: String| Handed::Failed(rmcp::model::CallToolResult::error(vec![rmcp::model::ContentBlock::text(text)]).into());
        let (reach, found) = match reach.unwrap_or_else(|e| Ok((Reach::Silent { sent: true, why: e.to_string() }, Vec::new()))) {
            Ok((r, found)) => (Ok(r), found),
            Err(e) => (Err(e), Vec::new()),
        };
        match reach {
            Ok(Reach::NoServer) => {
                silent(None);
                Handed::Here
            }
            Ok(Reach::Answer { version, is_error, mut text }) => {
                silent(None);
                if is_error
                    && let Some(note) = client::other_build(&version, &tool, &args, &text)
                    && let Ok(mut v) = serde_json::from_str::<Value>(&text)
                {
                    v["error"]["hint"] = json!(format!("{note}; restart the HTTP server of this workspace, then send the request again"));
                    text = v.to_string();
                }
                let content = vec![rmcp::model::ContentBlock::text(text)];
                Handed::Answer(if is_error { rmcp::model::CallToolResult::error(content) } else { rmcp::model::CallToolResult::success(content) }.into(), found)
            }
            Ok(Reach::Refused { why, hint, .. }) if writes => failed(client::refused(&why, hint)),
            Ok(Reach::Silent { sent, why }) if writes => {
                silent(Some(std::time::Instant::now()));
                let again = |id: &str| format!("call {tool} with request_id \"{id}\"");
                failed(client::silent(&args, again, sent, &why))
            }
            Ok(Reach::Silent { why, .. }) => {
                silent(Some(std::time::Instant::now()));
                eprintln!("seogo: no answer from the HTTP server ({why}); reading the files directly");
                Handed::Here
            }
            Err(e) if writes => failed(error_json(&format!("{e}; nothing was written"))),
            Ok(Reach::Refused { .. }) | Err(_) => Handed::Here,
        }
    }

    /// Run a write tool ([`crate::calls::write`]) with what MCP sent.
    fn write_once(
        &self,
        mut request: rmcp::model::CallToolRequestParams,
        context: rmcp::service::RequestContext<rmcp::RoleServer>,
        handle: &tokio::runtime::Handle,
    ) -> Result<rmcp::model::CallToolResponse, rmcp::ErrorData> {
        use rmcp::model::{CallToolResponse, ContentBlock};
        let (tool, args) = (request.name.to_string(), request.arguments.take().unwrap_or_default());
        // what is no answer of a tool goes back as it came
        let (mut res, mut other) = (None, None);
        let run = |args| {
            request.arguments = Some(args);
            match handle.block_on(self.tool_router.call(rmcp::handler::server::tool::ToolCallContext::new(self, request, context))) {
                Ok(CallToolResponse::Complete(r)) => {
                    let text: String = r.content.iter().filter_map(|c| c.as_text()).map(|t| t.text.as_str()).collect();
                    let failed = r.is_error == Some(true);
                    res = Some(r);
                    if failed { Err(text) } else { Ok(text) }
                }
                r => {
                    other = Some(r);
                    Err(String::new())
                }
            }
        };
        let said = crate::calls::write(&self.ws, &tool, args, |args| self.may_repeat(&tool, args), run);
        if let Some(r) = other {
            return r;
        }
        let failed = said.is_err();
        let (Ok(text) | Err(text)) = said;
        let mut r = res.unwrap_or_else(|| if failed { rmcp::model::CallToolResult::error(vec![]) } else { rmcp::model::CallToolResult::success(vec![]) });
        r.content = vec![ContentBlock::text(text)];
        Ok(r.into())
    }

    /// An answer given before goes only to a caller who may use the tool.
    fn may_repeat(&self, tool: &str, args: &Map<String, Value>) -> Result<(), String> {
        let s = |k: &str| args.get(k).and_then(Value::as_str).map(String::from);
        let who = Who { room: s("room"), room_token: s("room_token"), actor: s("actor") };
        if tool == crate::undo::TOOL {
            let needs = crate::undo::needs(&self.ws, &s("id").unwrap_or_default())?;
            return needs.into_iter().try_for_each(|(g, t)| self.auth(&g, t.as_deref(), &who, true).map(|_| ()));
        }
        if tool == crate::rename::TOOL {
            for x in args.get("changes").and_then(Value::as_array).into_iter().flatten() {
                // (by its old name it is not found any more)
                let ty = x["type"].as_str().map(String::from).or_else(|| self.node_type_of(x["id"].as_str()?, None).ok());
                self.auth("persona", ty.as_deref(), &who, true)?;
            }
            return Ok(());
        }
        self.auth(perms::write_group(tool), s("type").as_deref(), &who, true).map(|_| ())
    }

    /// Every tool runs on a blocking thread (file and git work never stalls the
    /// async runtime), and a panic becomes an error result instead of taking
    /// the connection down. A write interrupted by a panic is rolled back from
    /// its journal by the next write. A connection bound to a room fills in
    /// `room` and `room_token` for write tools and refuses different values.
    /// A write that is not accepted in time is answered with `not_accepted` and
    /// is never written ([`crate::accept`]).
    /// With `phases`, the time spent waiting for a thread and in each named
    /// step is recorded there.
    async fn run_tool(
        &self,
        mut request: rmcp::model::CallToolRequestParams,
        context: rmcp::service::RequestContext<rmcp::RoleServer>,
        phases: Option<PhaseSlot>,
    ) -> Result<rmcp::model::CallToolResponse, rmcp::ErrorData> {
        // background work (applying outside changes) waits while calls run
        let _busy = self.ws.scheduler().call_guard();
        let name = request.name.to_string();
        // (what may be written is asked again with the settings as they are)
        let bound_role = going_on(|| self.bound_role(&context.extensions));
        if self.tool_router.get(&name).is_none() || !going_on(|| self.visible(&name, bound_role.as_deref())) {
            // an unknown tool is a protocol error; the structured error rides in `data`
            let msg = format!("tool {name} is not available here (not configured, or not allowed for this connection)");
            let data = serde_json::from_str::<Value>(&error_json(&msg)).ok();
            return Err(rmcp::ErrorData::invalid_params(msg, data));
        }
        let bound = match going_on(|| self.bound_identity(&context.extensions)) {
            Ok(b) => b,
            Err(e) => return Ok(tool_error(&e)),
        };
        let read_only = self.tool_router.get(&name).and_then(|t| t.annotations.as_ref()).and_then(|a| a.read_only_hint) == Some(true);
        // these look at the files themselves, not at the graph: no change waits for them
        let on_disk = name.starts_with("file_");
        let read_bound = bound.clone();
        if let Some((room, token)) = bound
            && !read_only
        {
            let args = request.arguments.get_or_insert_with(Default::default);
            for (k, v) in [("room", room), ("room_token", token)] {
                match args.get(k) {
                    Some(Value::String(x)) if x != &v => {
                        return Ok(tool_error(&format!("{k} differs from the identity bound to this connection")));
                    }
                    Some(Value::String(_)) => {}
                    _ => {
                        args.insert(k.into(), Value::String(v));
                    }
                }
            }
        }
        let this = self.clone();
        let handle = tokio::runtime::Handle::current();
        let tool = name.clone();
        let queued = std::time::Instant::now();
        let gate = (!read_only).then(|| crate::accept::Gate::new(self.accept));
        if let Some(g) = &gate {
            g.may_repeat(request.arguments.as_ref().is_some_and(|a| a.get("request_id").is_some_and(|id| !id.is_null())));
        }
        let worker_gate = gate.clone();
        // why the answer is of an older state, asked where files may be read
        let trouble = Arc::new(std::sync::OnceLock::new());
        let told = trouble.clone();
        let mut worker = tokio::task::spawn_blocking(move || {
            let waited = queued.elapsed();
            if phases.is_some() {
                crate::calllog::begin();
            }
            #[cfg(debug_assertions)]
            if std::env::var("SEOGO_TEST_PANIC_TOOL").ok().as_deref() == Some(tool.as_str()) {
                panic!("test panic in {tool}");
            }
            let _ = &tool;
            let who = read_bound.map(|(room, token)| Who { room: Some(room), room_token: Some(token), actor: None });
            READ_WHO.with(|w| *w.borrow_mut() = who);
            // (of a call before, on this thread)
            crate::names::noted();
            // a lookup may run again, see below
            let again = (read_only && !on_disk).then(|| (request.clone(), context.clone(), loaded_at(&this.ws)));
            let r = match worker_gate {
                Some(g) => crate::accept::within(g, || this.write_once(request, context, &handle)),
                None => going_on(|| handle.block_on(this.tool_router.call(rmcp::handler::server::tool::ToolCallContext::new(&this, request, context)))),
            };
            // "not found" while changes wait may only mean the file is new:
            // apply them first (bounded), then look again
            let r = match again {
                Some((request, context, before)) if r.as_ref().is_ok_and(is_not_found) && changed_since(&this.ws, &before) => {
                    going_on(|| handle.block_on(this.tool_router.call(rmcp::handler::server::tool::ToolCallContext::new(&this, request, context))))
                }
                _ => r,
            };
            READ_WHO.with(|w| *w.borrow_mut() = None);
            if !on_disk && let Some(why) = this.ws.trouble().filter(|_| this.ws.shown().is_some()) {
                let _ = told.set(why);
            }
            if let Some(slot) = phases {
                let mut steps = crate::calllog::finish();
                steps["wait.thread"] = json!({"ms": (waited.as_secs_f64() * 10_000.0).round() / 10.0, "n": 1});
                *slot.lock().unwrap_or_else(|e| e.into_inner()) = steps;
            }
            r
        });
        let joined = match gate {
            None => worker.await,
            Some(g) => loop {
                let until = g.until();
                tokio::select! {
                    r = &mut worker => break r,
                    // the thread may hang in a read; it can no longer write
                    _ = tokio::time::sleep_until(until.into()) => {
                        // reading many files takes its own time
                        if g.until() > until {
                            continue;
                        }
                        if g.refuse() {
                            return Ok(tool_error(&g.error()));
                        }
                        break worker.await;
                    }
                }
            },
        };
        match joined {
            // arguments that do not fit the schema come back from the router
            // as plain text; give them the same JSON shape as every other error
            Ok(Ok(rmcp::model::CallToolResponse::Complete(res)))
                if res.is_error == Some(true)
                    && res.content.first().and_then(|c| c.as_text()).is_some_and(|t| t.text.starts_with("failed to deserialize parameters")) =>
            {
                let text = res.content[0].as_text().map(|t| t.text.clone()).unwrap_or_default();
                Ok(tool_error(&format!("invalid arguments: {}", text.trim_start_matches("failed to deserialize parameters:").trim())))
            }
            Ok(Ok(rmcp::model::CallToolResponse::Complete(res))) if !on_disk && (read_only || is_not_found_result(&res)) => {
                Ok(rmcp::model::CallToolResponse::Complete(self.mark_stale(res, trouble.get())))
            }
            Ok(r) => r,
            Err(e) if e.is_panic() => {
                Ok(tool_error(&format!("internal error in {name} (panic); a partial write, if any, is rolled back by the next write; see the server log")))
            }
            Err(e) => Ok(tool_error(&format!("{name}: {e}"))),
        }
    }

    /// Run the tool ([`Seogo::run_tool`]) and log the call when logging is on.
    /// `found`: what the server says of the rooms of this session, when that one ran it.
    async fn call_and_log(
        &self,
        request: rmcp::model::CallToolRequestParams,
        context: rmcp::service::RequestContext<rmcp::RoleServer>,
        found: &mut Option<Vec<crate::room_news::Found>>,
    ) -> Result<rmcp::model::CallToolResponse, rmcp::ErrorData> {
        let start = std::time::Instant::now();
        let ts = crate::util::now_rfc3339();
        let failed = match self.hand_on(&request).await {
            Handed::Answer(r, of_rooms) => {
                *found = Some(of_rooms);
                return Ok(r);
            }
            Handed::Failed(r) => Some(r),
            Handed::Here => None,
        };
        let Some(log) = self.log.clone() else {
            return match failed {
                Some(r) => Ok(r),
                None => self.run_tool(request, context, None).await,
            };
        };
        let tool = request.name.to_string();
        let args = crate::calllog::summarize_args(request.arguments.as_ref());
        let mut secrets = crate::calllog::secrets_in(request.arguments.as_ref());
        let writes = self.tool_router.get(&tool).and_then(|t| t.annotations.as_ref()).and_then(|a| a.read_only_hint) != Some(true);
        let transport = if context.extensions.get::<axum::http::request::Parts>().is_some() { "http" } else { self.transport() };
        let bound = self.bound_identity(&context.extensions).ok().flatten();
        let room = bound.as_ref().map(|(r, _)| r.clone());
        secrets.extend(bound.map(|(_, t)| t));
        let slot: PhaseSlot = Arc::new(std::sync::Mutex::new(json!({})));
        let call = crate::util::random_hex();
        let run = async {
            match failed {
                Some(r) => Ok(r),
                None => self.run_tool(request, context, Some(slot.clone())).await,
            }
        };
        tokio::pin!(run);
        // a call that runs long is logged while it runs too, so a hang leaves a trace
        let r = tokio::select! {
            r = &mut run => r,
            _ = tokio::time::sleep(std::time::Duration::from_millis(crate::calllog::SLOW_MS)) => {
                let running = json!({"ts": ts, "event": "running", "call": call, "tool": tool, "after_ms": crate::calllog::SLOW_MS, "transport": transport, "client": self.client, "seogo": crate::util::version(), "pid": std::process::id(), "room": room, "args": args});
                log.write_later(running);
                run.await
            }
        };
        let ms = (start.elapsed().as_secs_f64() * 10_000.0).round() / 10.0;
        let mut wrote = false;
        let (ok, bytes, error) = match &r {
            Ok(rmcp::model::CallToolResponse::Complete(res)) => {
                let text: String = res.content.iter().filter_map(|c| c.as_text()).map(|t| t.text.as_str()).collect();
                if res.is_error == Some(true) {
                    let (code, message) = crate::calllog::error_of(&text);
                    (false, text.len(), Some((code, message)))
                } else {
                    wrote = writes && crate::calllog::wrote(&text);
                    (true, text.len(), None)
                }
            }
            Ok(_) => (true, 0, None),
            Err(e) => (false, 0, Some((e.data.as_ref().and_then(|d| d["error"]["code"].as_str()).unwrap_or("protocol").to_string(), e.message.to_string()))),
        };
        let mut entry = json!({"ts": ts, "call": call, "tool": tool, "ms": ms, "ok": ok, "bytes": bytes, "transport": transport, "seogo": crate::util::version(), "pid": std::process::id(), "workspace": crate::util::display_path(&self.ws.root)});
        if let Some(c) = self.client {
            entry["client"] = json!(c);
        }
        if writes {
            entry["wrote"] = json!(wrote);
        }
        if let Some(room) = room {
            entry["room"] = json!(room);
        }
        entry["args"] = args;
        if let Some((code, message)) = error {
            entry["error"] = crate::calllog::error_entry(&code, &message, &secrets);
        }
        entry["steps"] = slot.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(w) = self.ws.watcher().filter(|w| w.active()) {
            let n = w.pending();
            if n > 0 {
                entry["pending_changes"] = json!(n);
            }
        }
        // file work stays off the async threads
        log.write_later(entry);
        r
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Seogo {
    /// A call of an MCP client: its answer, and whether a room it has is another one now.
    async fn call_tool(
        &self,
        request: rmcp::model::CallToolRequestParams,
        context: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<rmcp::model::CallToolResponse, rmcp::ErrorData> {
        let (asked, mut found) = (crate::room_news::asked(&request), None);
        // (one that a client started for itself looks at the files, with `--direct` too)
        let alone = context.extensions.get::<axum::http::request::Parts>().is_none();
        let r = self.call_and_log(request, context, &mut found).await?;
        Ok(self.rooms.with(&self.ws, alone, asked, found, r).await)
    }

    async fn list_tools(
        &self,
        request: Option<rmcp::model::PaginatedRequestParams>,
        context: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<rmcp::model::ListToolsResult, rmcp::ErrorData> {
        rmcp::handler::server::common::reject_cursor(request.as_ref())?;
        let role = self.bound_role(&context.extensions);
        let tools: Vec<rmcp::model::Tool> =
            self.tool_router.list_all().into_iter().filter(|t| !UNLISTED.contains(&t.name.as_ref()) && self.visible(&t.name, role.as_deref())).collect();
        Ok(rmcp::model::ListToolsResult { tools, ..Default::default() })
    }

    fn get_info(&self) -> ServerConfig {
        let text = match (self.ws.config(), self.ws.loaded().and_then(Result::ok)) {
            (Ok(cfg), s) => instructions(&cfg, s.as_ref().map(|s| &s.graph)),
            (Err(_), _) => format!("{INSTRUCTIONS}\n"),
        };
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("seogo", crate::util::version()))
            .with_instructions(text)
    }
}

/// What every client is told about the tools.
const INSTRUCTIONS: &str = "seogo: context, personas, memory and wiki over plain files. Start with workspace_types; use context_bundle for a room or session context in one call. Targets are `id`, bodies `text`. Writes take room, room_token, actor and support dry_run (diff=true for full diffs); write targets must be exact ids or aliases. The room token stays in the conversation log: it prevents mistakes, it is not a security boundary. Errors are {\"error\": {code, message, hint}}.";

/// The server instructions of a workspace.
pub fn instructions(cfg: &crate::config::Config, g: Option<&crate::graph::Graph>) -> String {
    crate::persona::instructions(cfg, g, INSTRUCTIONS)
}
