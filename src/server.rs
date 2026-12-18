//! MCP server (stdio or shared loopback HTTP), token, status, autostart
//! service commands and the interactive `seogo init`.
//!
//! The server never opens network connections; HTTP listens on 127.0.0.1
//! only and checks the Host header. It runs commands only when the owner
//! opts in: `[commit.schedule]` runs git, and hooks run only from the per-PC
//! local config (argv, no shell, in the workspace, with a timeout).

use crate::memory::ListFilter;
use crate::perms::{self, Caller};
use crate::store::Workspace;
use crate::{tools, wiki, write};
use rmcp::{
    ServerHandler,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{Implementation, ServerCapabilities, ServerConfig},
    schemars, tool, tool_handler, tool_router,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::sync::Arc;

// ------------------------------------------------------------------ tokens

/// 24 random bytes from the operating system's CSPRNG, as hex.
pub fn random_token() -> String {
    let mut buf = [0u8; 24];
    getrandom::fill(&mut buf).expect("the operating system random number generator failed");
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn load_or_create_token(token_file: &str) -> Result<String, String> {
    let path = perms::expand(token_file);
    if let Ok(t) = std::fs::read_to_string(&path) {
        let t = t.trim().to_string();
        if t.len() >= 16 {
            return Ok(t);
        }
    }
    let t = random_token();
    perms::write_private(Path::new(&path), t.as_bytes())?;
    Ok(t)
}

// ------------------------------------------------------------------ requests

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub struct Who {
    /// Chat room name (e.g. the room title). Required by write tools when the workspace says so.
    #[serde(default)]
    pub room: Option<String>,
    /// Room token issued with `seogo token --room <name>`; grants the room's role.
    #[serde(default)]
    pub room_token: Option<String>,
    /// Who is writing (person or agent name), recorded in the audit log.
    #[serde(default)]
    pub actor: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct Empty {}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct GetReq {
    /// Node id or alias (name, tag, folder ...).
    pub id: String,
    #[serde(default, rename = "type")]
    pub ty: Option<String>,
    /// Fields to return (default: all).
    #[serde(default)]
    pub fields: Vec<String>,
    /// Docs to include in full (default: the type's default_docs).
    #[serde(default)]
    pub docs: Vec<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct GetManyReq {
    #[serde(default)]
    pub ids: Vec<String>,
    #[serde(default, rename = "type")]
    pub ty: Option<String>,
    /// Filter. Short form: {"status": "active", "team": {"in": ["a", "b"]}} (all must hold).
    /// Long form: {"all": [{"field": "status", "eq": "active"}, {"any": [...]}, {"not": {...}}]};
    /// operators eq, ne, in, matches (regex), exists, contains.
    #[serde(default)]
    pub filter: Option<Value>,
    #[serde(default)]
    pub fields: Vec<String>,
    #[serde(default)]
    pub docs: Vec<String>,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct QueryReq {
    #[serde(rename = "type")]
    pub ty: String,
    /// Filter, e.g. {"status": "active"} or {"all": [{"field": "team", "in": ["a"]}]} (see get_many).
    #[serde(default)]
    pub filter: Option<Value>,
    #[serde(default)]
    pub fields: Vec<String>,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct SearchReq {
    pub text: String,
    #[serde(default, rename = "type")]
    pub ty: Option<String>,
    /// Filter on the matching nodes (see get_many).
    #[serde(default)]
    pub filter: Option<Value>,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct RelatedReq {
    pub id: String,
    /// Relation name (outgoing edges); "<-name" follows it backwards. Default: all relations, both directions.
    #[serde(default)]
    pub relation: Option<String>,
    /// Steps to follow (1-10, default 1).
    #[serde(default)]
    pub depth: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct BundleReq {
    /// Bundle name (see list_types).
    pub name: String,
    /// Target node id or alias (e.g. a room name).
    pub target: String,
    /// For pick bundles: the people who will speak.
    #[serde(default)]
    pub people: Vec<String>,
    /// Optional extra docs to include.
    #[serde(default)]
    pub include: Vec<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct MemAddReq {
    pub owner: String,
    pub text: String,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Date of the fact (YYYY-MM-DD); default today.
    #[serde(default)]
    pub date: Option<String>,
    /// Optional expiry date for temporary facts.
    #[serde(default)]
    pub expires: Option<String>,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(flatten)]
    pub who: Who,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct MemUpdateReq {
    pub id: String,
    pub text: String,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(flatten)]
    pub who: Who,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct MemForgetReq {
    pub id: String,
    pub reason: String,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(flatten)]
    pub who: Who,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct MemListReq {
    #[serde(default)]
    pub owner: Option<String>,
    #[serde(flatten)]
    pub filter: ListFilter,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct MemSearchReq {
    pub text: String,
    #[serde(default)]
    pub owner: Option<String>,
    #[serde(default)]
    pub include_archived: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct NodeCreateReq {
    #[serde(rename = "type")]
    pub ty: String,
    /// Fields of the new node (e.g. name, team, role, slug). `id` is assigned when omitted.
    pub fields: Map<String, Value>,
    /// Doc name -> full text (overrides templates).
    #[serde(default)]
    pub docs: Map<String, Value>,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub confirm: Option<String>,
    #[serde(flatten)]
    pub who: Who,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct NodeUpdateReq {
    pub id: String,
    #[serde(default, rename = "type")]
    pub ty: Option<String>,
    /// Changed fields only (update) or every field (replace).
    #[serde(default)]
    pub fields: Map<String, Value>,
    /// Doc name -> full new text.
    #[serde(default)]
    pub docs: Map<String, Value>,
    #[serde(default)]
    pub dry_run: bool,
    /// Token from the dry run, after the owner approved it (confirmation gates).
    #[serde(default)]
    pub confirm: Option<String>,
    #[serde(flatten)]
    pub who: Who,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct NodeDeleteReq {
    pub id: String,
    #[serde(default, rename = "type")]
    pub ty: Option<String>,
    pub reason: String,
    /// Really delete files instead of archiving (only where configured; always gated).
    #[serde(default)]
    pub purge: bool,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub confirm: Option<String>,
    #[serde(flatten)]
    pub who: Who,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct NodeSuspendReq {
    pub id: String,
    #[serde(default, rename = "type")]
    pub ty: Option<String>,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub confirm: Option<String>,
    #[serde(flatten)]
    pub who: Who,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ResRegisterReq {
    pub owner: String,
    pub kind: String,
    /// Workspace-relative path (link kinds).
    #[serde(default)]
    pub path: Option<String>,
    /// File to copy (copy kinds): workspace-relative, or absolute inside `[resources] import_roots`.
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(flatten)]
    pub who: Who,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ResUpdateReq {
    pub id: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub replace_with: Option<String>,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(flatten)]
    pub who: Who,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ResDeleteReq {
    pub id: String,
    pub reason: String,
    #[serde(default)]
    pub purge: bool,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub confirm: Option<String>,
    #[serde(flatten)]
    pub who: Who,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ResListReq {
    #[serde(default)]
    pub owner: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    /// active (default), archived, purged or all.
    #[serde(default)]
    pub status: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct IdReq {
    pub id: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct PageListReq {
    #[serde(default)]
    pub prefix: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct LintReq {
    /// Max items per category (default 50).
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct PageCreateReq {
    pub title: String,
    pub body: String,
    #[serde(default)]
    pub slug: Option<String>,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(flatten)]
    pub who: Who,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct PageUpdateReq {
    pub id: String,
    /// Full new page text.
    pub text: String,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(flatten)]
    pub who: Who,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct PageArchiveReq {
    pub id: String,
    pub reason: String,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub confirm: Option<String>,
    #[serde(flatten)]
    pub who: Who,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct IngestReq {
    pub title: String,
    pub content: String,
    #[serde(default)]
    pub source_url: Option<String>,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(flatten)]
    pub who: Who,
}

// ------------------------------------------------------------------ server

#[derive(Clone)]
pub struct Seogo {
    ws: Arc<Workspace>,
    hooks: crate::config::HooksConfig,
    tool_router: ToolRouter<Self>,
}

fn out(v: Result<Value, String>) -> Result<String, String> {
    v.map(|v| serde_json::to_string_pretty(&v).unwrap())
}

impl Seogo {
    pub fn new(ws: Arc<Workspace>) -> Self {
        Self::with_hooks(ws, Default::default())
    }

    /// `hooks`: commands from the per-PC local config (never from the repository).
    pub fn with_hooks(ws: Arc<Workspace>, hooks: crate::config::HooksConfig) -> Self {
        Seogo { ws, hooks, tool_router: Self::tool_router() }
    }

    /// Reads need the "read" group in the caller's role (the default role here).
    fn read(&self, node_type: Option<&str>) -> Result<(), String> {
        self.auth("read", node_type, &Who::default(), false).map(|_| ())
    }

    fn auth(&self, group: &str, node_type: Option<&str>, who: &Who, write: bool) -> Result<Caller, String> {
        let cfg = self.ws.config()?;
        perms::authorize(
            &cfg,
            &perms::Request { group, node_type, room: who.room.as_deref(), room_token: who.room_token.as_deref(), actor: who.actor.as_deref(), write },
        )
    }

    fn node_type_of(&self, id: &str, ty: Option<&str>) -> Result<String, String> {
        let s = self.ws.snapshot()?;
        let types: Vec<String> = ty.map(|t| vec![t.to_string()]).unwrap_or_default();
        let i = crate::bundle::resolve_exact(&s.graph, id, &types)?;
        Ok(s.graph.nodes[i].ty.clone())
    }

    fn audit_memory(&self, caller: &Caller, tool: &str, owner: &str) {
        let _ = tools::audit_memory(&self.ws, caller, tool, owner);
        self.changed(caller, tool, &json!([owner]));
    }

    /// on_change hook after a successful write.
    fn changed(&self, caller: &Caller, tool: &str, detail: &Value) {
        if !self.hooks.on_change.is_empty() {
            let v = json!({"tool": tool, "room": caller.room, "actor": caller.actor, "detail": detail});
            crate::schedule::spawn_hook(&self.ws.root, self.hooks.on_change.clone(), "SEOGO_CHANGE", v.to_string());
        }
    }

    fn wrote(&self, caller: &Caller, tool: &str, v: Result<Value, String>) -> Result<String, String> {
        if let Ok(x) = &v
            && x["ok"] == true
        {
            self.changed(caller, tool, &x["changed"]);
        }
        out(v)
    }
}

#[tool_router]
impl Seogo {
    #[tool(description = "List node types, relations, bundles and counts. Start here.")]
    fn list_types(&self, Parameters(_r): Parameters<Empty>) -> Result<String, String> {
        self.read(None)?;
        out(tools::list_types(&self.ws))
    }

    #[tool(description = "Get one node by id or alias, with fields, relations and selected docs.")]
    fn get(&self, Parameters(r): Parameters<GetReq>) -> Result<String, String> {
        self.read(r.ty.as_deref())?;
        out(tools::get(&self.ws, &r.id, r.ty.as_deref(), &r.fields, &r.docs))
    }

    #[tool(description = "Get several nodes by ids or by a filter.")]
    fn get_many(&self, Parameters(r): Parameters<GetManyReq>) -> Result<String, String> {
        self.read(r.ty.as_deref())?;
        out(tools::get_many(&self.ws, &r.ids, r.ty.as_deref(), r.filter.as_ref(), &r.fields, &r.docs, r.limit.unwrap_or(50)))
    }

    #[tool(description = "Filter nodes of a type by fields.")]
    fn query(&self, Parameters(r): Parameters<QueryReq>) -> Result<String, String> {
        self.read(Some(&r.ty))?;
        out(tools::query(&self.ws, &r.ty, r.filter.as_ref(), &r.fields, r.limit.unwrap_or(100)))
    }

    #[tool(description = "Full-text search over all docs (every term must match); returns passages with line numbers.")]
    fn search(&self, Parameters(r): Parameters<SearchReq>) -> Result<String, String> {
        self.read(r.ty.as_deref())?;
        out(tools::search(&self.ws, &r.text, r.ty.as_deref(), r.filter.as_ref(), r.limit.unwrap_or(10)))
    }

    #[tool(description = "Nodes related to a node (both directions), optionally one relation and depth.")]
    fn related(&self, Parameters(r): Parameters<RelatedReq>) -> Result<String, String> {
        self.read(None)?;
        out(tools::related(&self.ws, &r.id, r.relation.as_deref(), r.depth.unwrap_or(1)))
    }

    #[tool(
        description = "Render a context bundle (e.g. everything a room needs before speaking) as one text. Use once per session instead of reading files one by one."
    )]
    fn bundle(&self, Parameters(r): Parameters<BundleReq>) -> Result<String, String> {
        self.read(None)?;
        tools::bundle(&self.ws, &r.name, &r.target, &r.people, &r.include)
    }

    #[tool(description = "Load everything and run all consistency checks.")]
    fn check(&self, Parameters(_r): Parameters<Empty>) -> Result<String, String> {
        self.read(None)?;
        out(tools::check(&self.ws))
    }

    #[tool(description = "Add one dated fact to a node's memory (idempotent).")]
    fn memory_add(&self, Parameters(r): Parameters<MemAddReq>) -> Result<String, String> {
        let c = self.auth("memory", None, &r.who, !r.dry_run)?;
        let src = format!("mcp:{}:{}", c.room, c.actor);
        let v = tools::memory_add(
            &self.ws,
            tools::NewMemory {
                owner: &r.owner,
                text: &r.text,
                tags: &r.tags,
                date: r.date.as_deref(),
                expires: r.expires.as_deref(),
                source: &src,
                dry_run: r.dry_run,
            },
        )?;
        if let Some(o) = v["item"]["owner"].as_str().filter(|_| !r.dry_run && v.get("duplicate").is_none()) {
            self.audit_memory(&c, "memory_add", o);
        }
        out(Ok(v))
    }

    #[tool(description = "Correct a memory entry (append mode keeps the old one archived).")]
    fn memory_update(&self, Parameters(r): Parameters<MemUpdateReq>) -> Result<String, String> {
        let c = self.auth("memory", None, &r.who, !r.dry_run)?;
        let v = tools::memory_update(&self.ws, &r.id, &r.text, r.dry_run)?;
        if let Some(o) = v["item"]["owner"].as_str() {
            self.audit_memory(&c, "memory_update", o);
        }
        out(Ok(v))
    }

    #[tool(description = "Archive (never delete) a memory entry with a reason.")]
    fn memory_forget(&self, Parameters(r): Parameters<MemForgetReq>) -> Result<String, String> {
        let c = self.auth("memory", None, &r.who, !r.dry_run)?;
        let v = tools::memory_forget(&self.ws, &r.id, &r.reason, r.dry_run)?;
        if let Some(o) = v["archived"]["owner"].as_str() {
            self.audit_memory(&c, "memory_forget", o);
        }
        out(Ok(v))
    }

    #[tool(description = "List memory entries (active by default) of one owner or all.")]
    fn memory_list(&self, Parameters(r): Parameters<MemListReq>) -> Result<String, String> {
        self.read(None)?;
        out(tools::memory_list(&self.ws, r.owner.as_deref(), &r.filter))
    }

    #[tool(description = "Search memory entries.")]
    fn memory_search(&self, Parameters(r): Parameters<MemSearchReq>) -> Result<String, String> {
        self.read(None)?;
        out(tools::memory_search(&self.ws, &r.text, r.owner.as_deref(), r.include_archived))
    }

    #[tool(description = "Create a node (e.g. hire a persona): appends to the event log and creates its folder from templates. Use dry_run first.")]
    fn node_create(&self, Parameters(r): Parameters<NodeCreateReq>) -> Result<String, String> {
        let c = self.auth("persona", Some(&r.ty), &r.who, true)?;
        let o = write::Opts { caller: &c, tool: "node_create", dry_run: r.dry_run, confirm: r.confirm.as_deref() };
        self.wrote(&c, "node_create", write::node_create(&self.ws, &r.ty, r.fields, r.docs, &o))
    }

    #[tool(description = "Change some fields (through the event log) and/or writable docs of a node.")]
    fn node_update(&self, Parameters(r): Parameters<NodeUpdateReq>) -> Result<String, String> {
        let ty = self.node_type_of(&r.id, r.ty.as_deref())?;
        let c = self.auth("persona", Some(&ty), &r.who, true)?;
        let o = write::Opts { caller: &c, tool: "node_update", dry_run: r.dry_run, confirm: r.confirm.as_deref() };
        self.wrote(&c, "node_update", write::node_update(&self.ws, &r.id, Some(&ty), r.fields, r.docs, &o))
    }

    #[tool(description = "Replace every field and given docs of a node. Needs confirmation when configured.")]
    fn node_replace(&self, Parameters(r): Parameters<NodeUpdateReq>) -> Result<String, String> {
        let ty = self.node_type_of(&r.id, r.ty.as_deref())?;
        let c = self.auth("persona", Some(&ty), &r.who, true)?;
        let o = write::Opts { caller: &c, tool: "node_replace", dry_run: r.dry_run, confirm: r.confirm.as_deref() };
        self.wrote(&c, "node_replace", write::node_replace(&self.ws, &r.id, Some(&ty), r.fields, r.docs, &o))
    }

    #[tool(description = "End (archive) a node, e.g. a departure. Files stay. purge=true really deletes (only where allowed, always gated).")]
    fn node_delete(&self, Parameters(r): Parameters<NodeDeleteReq>) -> Result<String, String> {
        let ty = self.node_type_of(&r.id, r.ty.as_deref())?;
        let c = self.auth("persona", Some(&ty), &r.who, true)?;
        let o = write::Opts { caller: &c, tool: "node_delete", dry_run: r.dry_run, confirm: r.confirm.as_deref() };
        self.wrote(&c, "node_delete", write::node_delete(&self.ws, &r.id, Some(&ty), &r.reason, r.purge, &o))
    }

    #[tool(description = "Reopen an ended node with the same id (e.g. rehire).")]
    fn node_restore(&self, Parameters(r): Parameters<NodeUpdateReq>) -> Result<String, String> {
        let ty = self.node_type_of(&r.id, r.ty.as_deref())?;
        let c = self.auth("persona", Some(&ty), &r.who, true)?;
        let o = write::Opts { caller: &c, tool: "node_restore", dry_run: r.dry_run, confirm: r.confirm.as_deref() };
        self.wrote(&c, "node_restore", write::node_restore(&self.ws, &r.id, Some(&ty), r.fields, &o))
    }

    #[tool(description = "Put a node to sleep (dormant persona): it stays on file but does not take part.")]
    fn node_suspend(&self, Parameters(r): Parameters<NodeSuspendReq>) -> Result<String, String> {
        let ty = self.node_type_of(&r.id, r.ty.as_deref())?;
        let c = self.auth("persona", Some(&ty), &r.who, true)?;
        let o = write::Opts { caller: &c, tool: "node_suspend", dry_run: r.dry_run, confirm: r.confirm.as_deref() };
        self.wrote(&c, "node_suspend", write::node_suspend(&self.ws, &r.id, Some(&ty), &r.reason, false, &o))
    }

    #[tool(description = "Wake a dormant node.")]
    fn node_resume(&self, Parameters(r): Parameters<NodeSuspendReq>) -> Result<String, String> {
        let ty = self.node_type_of(&r.id, r.ty.as_deref())?;
        let c = self.auth("persona", Some(&ty), &r.who, true)?;
        let o = write::Opts { caller: &c, tool: "node_resume", dry_run: r.dry_run, confirm: r.confirm.as_deref() };
        self.wrote(&c, "node_suspend", write::node_suspend(&self.ws, &r.id, Some(&ty), &r.reason, true, &o))
    }

    #[tool(description = "Register a file (image, document ...) as a resource of a node. Files are referenced by path, never returned as binary.")]
    fn resource_register(&self, Parameters(r): Parameters<ResRegisterReq>) -> Result<String, String> {
        let c = self.auth("resource", None, &r.who, true)?;
        let o = write::Opts { caller: &c, tool: "resource_register", dry_run: r.dry_run, confirm: None };
        let a = write::RegisterArgs { owner: &r.owner, kind: &r.kind, path: r.path.as_deref(), source: r.source.as_deref(), description: &r.description };
        self.wrote(&c, "resource_register", write::resource_register(&self.ws, &a, &o))
    }

    #[tool(description = "Update a resource's description or replace its copied file.")]
    fn resource_update(&self, Parameters(r): Parameters<ResUpdateReq>) -> Result<String, String> {
        let c = self.auth("resource", None, &r.who, true)?;
        let o = write::Opts { caller: &c, tool: "resource_update", dry_run: r.dry_run, confirm: None };
        self.wrote(&c, "resource_update", write::resource_update(&self.ws, &r.id, r.description.as_deref(), r.replace_with.as_deref(), &o))
    }

    #[tool(description = "Archive a resource (purge=true deletes a copied file; gated).")]
    fn resource_delete(&self, Parameters(r): Parameters<ResDeleteReq>) -> Result<String, String> {
        let c = self.auth("resource", None, &r.who, true)?;
        let o = write::Opts { caller: &c, tool: "resource_delete", dry_run: r.dry_run, confirm: r.confirm.as_deref() };
        self.wrote(&c, "resource_delete", write::resource_delete(&self.ws, &r.id, &r.reason, r.purge, &o))
    }

    #[tool(description = "List resources (absolute paths, existence) by owner/kind/status.")]
    fn resource_list(&self, Parameters(r): Parameters<ResListReq>) -> Result<String, String> {
        self.read(None)?;
        out(write::resource_list(&self.ws, r.owner.as_deref(), r.kind.as_deref(), r.status.as_deref()))
    }

    #[tool(description = "One resource with hash verification.")]
    fn resource_get(&self, Parameters(r): Parameters<IdReq>) -> Result<String, String> {
        self.read(None)?;
        out(write::resource_get(&self.ws, &r.id))
    }

    #[tool(description = "Wiki page with links and backlinks.")]
    fn wiki_page_get(&self, Parameters(r): Parameters<IdReq>) -> Result<String, String> {
        self.read(None)?;
        out(wiki::page_get(&self.ws, &r.id))
    }

    #[tool(description = "List wiki pages.")]
    fn wiki_page_list(&self, Parameters(r): Parameters<PageListReq>) -> Result<String, String> {
        self.read(None)?;
        out(wiki::page_list(&self.ws, r.prefix.as_deref()))
    }

    #[tool(description = "Lint the wiki: broken links, orphans, stale pages, contradiction candidates, unsourced numbers.")]
    fn wiki_lint(&self, Parameters(r): Parameters<LintReq>) -> Result<String, String> {
        self.read(None)?;
        out(wiki::lint_ws(&self.ws, r.limit.unwrap_or(50)))
    }

    #[tool(description = "Changes seogo made to a wiki page.")]
    fn wiki_history(&self, Parameters(r): Parameters<IdReq>) -> Result<String, String> {
        self.read(None)?;
        out(wiki::history(&self.ws, &r.id))
    }

    #[tool(description = "Store a raw source in the wiki's raw folder (then summarise it into pages).")]
    fn wiki_ingest(&self, Parameters(r): Parameters<IngestReq>) -> Result<String, String> {
        let c = self.auth("wiki", None, &r.who, true)?;
        self.wrote(
            &c,
            "ingest",
            wiki::ingest(&self.ws, &r.title, &r.content, r.source_url.as_deref(), &wiki::WriteOpts { caller: &c, dry_run: r.dry_run, confirm: None }),
        )
    }

    #[tool(description = "Create a wiki page (index and log are updated).")]
    fn wiki_page_create(&self, Parameters(r): Parameters<PageCreateReq>) -> Result<String, String> {
        let c = self.auth("wiki", None, &r.who, true)?;
        self.wrote(
            &c,
            "page_create",
            wiki::page_create(&self.ws, &r.title, &r.body, r.slug.as_deref(), &wiki::WriteOpts { caller: &c, dry_run: r.dry_run, confirm: None }),
        )
    }

    #[tool(description = "Replace a wiki page's text.")]
    fn wiki_page_update(&self, Parameters(r): Parameters<PageUpdateReq>) -> Result<String, String> {
        let c = self.auth("wiki", None, &r.who, true)?;
        self.wrote(&c, "page_update", wiki::page_update(&self.ws, &r.id, &r.text, &wiki::WriteOpts { caller: &c, dry_run: r.dry_run, confirm: None }))
    }

    #[tool(description = "Archive a wiki page (kept on disk, removed from the index).")]
    fn wiki_page_archive(&self, Parameters(r): Parameters<PageArchiveReq>) -> Result<String, String> {
        let c = self.auth("wiki", None, &r.who, true)?;
        self.wrote(
            &c,
            "page_archive",
            wiki::page_archive(&self.ws, &r.id, &r.reason, &wiki::WriteOpts { caller: &c, dry_run: r.dry_run, confirm: r.confirm.as_deref() }),
        )
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Seogo {
    /// Every tool runs on a blocking thread (file and git work never stalls the
    /// async runtime), and a panic becomes an error result instead of taking
    /// the connection down. A write interrupted by a panic is rolled back from
    /// its journal by the next write.
    async fn call_tool(
        &self,
        request: rmcp::model::CallToolRequestParams,
        context: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<rmcp::model::CallToolResponse, rmcp::ErrorData> {
        let this = self.clone();
        let name = request.name.to_string();
        let handle = tokio::runtime::Handle::current();
        let tool = name.clone();
        let joined = tokio::task::spawn_blocking(move || {
            #[cfg(debug_assertions)]
            if std::env::var("SEOGO_TEST_PANIC_TOOL").ok().as_deref() == Some(tool.as_str()) {
                panic!("test panic in {tool}");
            }
            let _ = &tool;
            let tcc = rmcp::handler::server::tool::ToolCallContext::new(&this, request, context);
            handle.block_on(this.tool_router.call(tcc))
        })
        .await;
        match joined {
            Ok(r) => r,
            Err(e) if e.is_panic() => Err(rmcp::ErrorData::internal_error(
                format!("internal error in {name} (panic); a partial write, if any, is rolled back by the next write; see the server log"),
                None,
            )),
            Err(e) => Err(rmcp::ErrorData::internal_error(format!("{name}: {e}"), None)),
        }
    }

    fn get_info(&self) -> ServerConfig {
        let extra = self.ws.config().map(|c| c.settings.instructions.clone()).unwrap_or_default();
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("seogo", env!("CARGO_PKG_VERSION")))
            .with_instructions(format!(
            "seogo: context, personas, memory and wiki over plain files. Start with list_types; use bundle for a room or session context in one call. Writes take room, room_token, actor and support dry_run.\n{extra}"
        ))
    }
}

// ------------------------------------------------------------------ run

/// Per-user state folder for instance locks ($SEOGO_STATE_DIR overrides).
fn lock_dir() -> PathBuf {
    std::env::var("SEOGO_STATE_DIR").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from(perms::expand("%LOCALAPPDATA%/seogo")))
}

fn instance_paths(ws: &Workspace) -> (PathBuf, PathBuf) {
    let h = format!("{:016x}", crate::util::fnv64(ws.root.to_string_lossy().as_bytes()));
    (lock_dir().join(format!("{h}.lock")), lock_dir().join(format!("{h}.json")))
}

pub fn run(ws: Workspace, http: bool, port: Option<u16>) -> Result<(), String> {
    run_with(ws, http, port)
}

/// Largest MCP or HTTP request body accepted (bytes).
pub const MAX_BODY: usize = 4 * 1024 * 1024;

/// Refuse requests whose Host is not this loopback server (DNS rebinding).
fn host_ok(headers: &axum::http::HeaderMap, port: u16) -> bool {
    let Some(h) = headers.get(axum::http::header::HOST).and_then(|v| v.to_str().ok()) else { return false };
    let h = h.to_ascii_lowercase();
    ["127.0.0.1", "localhost", "[::1]"].iter().any(|n| h == *n || h == format!("{n}:{port}"))
}

fn bearer_ok(headers: &axum::http::HeaderMap, token: &str) -> bool {
    headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .is_some_and(|t| perms::same_secret(t.trim(), token))
}

pub fn run_with(ws: Workspace, http: bool, port: Option<u16>) -> Result<(), String> {
    let cfg = ws.config()?;
    // commands come only from this PC's local config, never from the repository
    let hooks = crate::local::load(&ws.root)?.hooks;
    if !cfg.hooks.on_change.is_empty() || !cfg.hooks.on_commit.is_empty() {
        eprintln!("seogo: [hooks] in the workspace config is ignored; put hooks in {}", crate::util::display_path(&crate::local::path(&ws.root)));
    }
    let port = port.unwrap_or(cfg.server.port);
    // finish transactions a crash left behind (only when writes are on)
    if cfg.write.enabled {
        for r in crate::txn::recover(&ws.root, &cfg.write.audit_log)? {
            eprintln!("seogo: recovered transaction {r}");
        }
    }
    let ws = Arc::new(ws);
    // warm up (fails fast on a broken config)
    ws.snapshot()?;
    ws.memory()?;
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().map_err(|e| e.to_string())?;
    if !http {
        return rt.block_on(async move {
            use rmcp::ServiceExt;
            let svc = Seogo::with_hooks(ws, hooks).serve(rmcp::transport::stdio()).await.map_err(|e| e.to_string())?;
            svc.waiting().await.map_err(|e| e.to_string())?;
            Ok(())
        });
    }
    let (lock_path, info_path) = instance_paths(&ws);
    std::fs::create_dir_all(lock_dir()).map_err(|e| e.to_string())?;
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&lock_path).map_err(|e| e.to_string())?;
    if lock.try_lock().is_err() {
        return Err(format!("a seogo server is already running for {} (see `seogo status`)", crate::util::display_path(&ws.root)));
    }
    let token = load_or_create_token(&cfg.server.token_file)?;
    let started = crate::util::now_rfc3339();
    std::fs::write(
        &info_path,
        json!({"pid": std::process::id(), "port": port, "workspace": crate::util::display_path(&ws.root), "started": started}).to_string(),
    )
    .map_err(|e| e.to_string())?;
    let res = rt.block_on(async move {
        use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager};
        let ws2 = ws.clone();
        let hooks2 = hooks.clone();
        let service =
            StreamableHttpService::new(move || Ok(Seogo::with_hooks(ws2.clone(), hooks2.clone())), Arc::new(LocalSessionManager::default()), StreamableHttpServerConfig::default());
        let ws3 = ws.clone();
        let health = move || {
            let ws = ws3.clone();
            let started = started.clone();
            async move {
                let (ok, detail) = match ws.snapshot() {
                    Ok(s) => (true, json!({"nodes": s.graph.nodes.len(), "load_ms": s.load_ms as u64, "loaded_at": s.loaded_at})),
                    Err(e) => (false, json!({"error": e})),
                };
                axum::Json(json!({"ok": ok, "name": "seogo", "version": env!("CARGO_PKG_VERSION"), "workspace": crate::util::display_path(&ws.root), "pid": std::process::id(), "started": started, "graph": detail}))
            }
        };
        let ws4 = ws.clone();
        let bundle = move |axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>| {
            let ws = ws4.clone();
            async move { bundle_endpoint(&ws, &q) }
        };
        // the same endpoints with the token in an Authorization: Bearer header
        let bearer_token = token.clone();
        let bearer = axum::Router::new()
            .route("/health", axum::routing::get(health.clone()))
            .route("/bundle", axum::routing::get(bundle.clone()))
            .nest_service("/mcp", service.clone())
            .route_layer(axum::middleware::from_fn(move |req: axum::extract::Request, next: axum::middleware::Next| {
                let ok = bearer_ok(req.headers(), &bearer_token);
                async move {
                    use axum::response::IntoResponse;
                    if ok { next.run(req).await } else { (axum::http::StatusCode::UNAUTHORIZED, "missing or wrong bearer token").into_response() }
                }
            }));
        let app = axum::Router::new()
            .route(&format!("/health/{token}"), axum::routing::get(health))
            .route(&format!("/bundle/{token}"), axum::routing::get(bundle))
            .nest_service(&format!("/mcp/{token}"), service)
            .merge(bearer)
            .layer(axum::extract::DefaultBodyLimit::max(MAX_BODY))
            .layer(axum::middleware::from_fn(move |req: axum::extract::Request, next: axum::middleware::Next| {
                let host = host_ok(req.headers(), port);
                let too_big = req
                    .headers()
                    .get(axum::http::header::CONTENT_LENGTH)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse::<usize>().ok())
                    .is_some_and(|n| n > MAX_BODY);
                async move {
                    use axum::response::IntoResponse;
                    if !host {
                        (axum::http::StatusCode::FORBIDDEN, "unexpected Host header").into_response()
                    } else if too_big {
                        (axum::http::StatusCode::PAYLOAD_TOO_LARGE, "request body too large").into_response()
                    } else {
                        next.run(req).await
                    }
                }
            }));
        if cfg.commit.schedule.as_ref().is_some_and(|s| s.enabled) {
            crate::schedule::start(ws.clone(), hooks.clone());
            eprintln!("seogo: daily commit scheduled at {}", cfg.commit.schedule.as_ref().unwrap().at);
        }
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.map_err(|e| format!("127.0.0.1:{port}: {e}"))?;
        eprintln!("seogo serving {} on http://127.0.0.1:{port}/mcp/<token> (token in {})", crate::util::display_path(&ws.root), perms::expand(&cfg.server.token_file));
        axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = tokio::signal::ctrl_c().await;
            })
            .await
            .map_err(|e| e.to_string())
    });
    let _ = std::fs::remove_file(&info_path);
    drop(lock);
    res
}

fn csv(s: Option<&String>) -> Vec<String> {
    s.map(|x| x.split(',').map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect()).unwrap_or_default()
}

/// GET /bundle/<token>?name=&target=&people=&include=&workspace= (plain text).
fn bundle_endpoint(ws: &Workspace, q: &std::collections::HashMap<String, String>) -> (axum::http::StatusCode, String) {
    use axum::http::StatusCode;
    if let Some(w) = q.get("workspace") {
        let same = std::path::Path::new(w).canonicalize().map(|p| p == ws.root).unwrap_or(false);
        if !same {
            return (StatusCode::CONFLICT, "this server serves another workspace".into());
        }
    }
    let (Some(name), Some(target)) = (q.get("name"), q.get("target")) else {
        return (StatusCode::BAD_REQUEST, "name and target are required".into());
    };
    match tools::bundle(ws, name, target, &csv(q.get("people")), &csv(q.get("include"))) {
        Ok(t) => (StatusCode::OK, t),
        Err(e) => (StatusCode::UNPROCESSABLE_ENTITY, e),
    }
}

/// Ask a running HTTP server for its health (plain HTTP over loopback).
pub fn status(ws: &Workspace) -> Result<i32, String> {
    let cfg = ws.config()?;
    let (_, info_path) = instance_paths(ws);
    let info: Value = std::fs::read_to_string(&info_path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    let port = info["port"].as_u64().map(|p| p as u16).unwrap_or(cfg.server.port);
    let token = match std::fs::read_to_string(perms::expand(&cfg.server.token_file)) {
        Ok(t) => t.trim().to_string(),
        Err(_) => {
            println!("{}", json!({"running": false, "reason": "no token file yet (run `seogo token`)"}));
            return Ok(1);
        }
    };
    match crate::client::get(port, &format!("/health/{token}"), std::time::Duration::from_secs(2), std::time::Duration::from_secs(10)) {
        Ok((200, body)) => {
            println!("{}", body.trim());
            Ok(0)
        }
        Ok((code, _)) => {
            println!("{}", json!({"running": false, "port": port, "error": format!("HTTP {code} (another program or a different token)")}));
            Ok(1)
        }
        Err(e) => {
            println!("{}", json!({"running": false, "port": port, "error": e}));
            Ok(1)
        }
    }
}

/// Print (never run) the command that starts the server at login.
pub fn service(ws: &Workspace, sub: &str) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe = exe.to_string_lossy();
    let root = ws.root.to_string_lossy().trim_start_matches(r"\\?\").to_string();
    let name = format!("seogo-{}", ws.root.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default());
    let install = sub == "install";
    if !install && sub != "uninstall" {
        return Err("service install|uninstall".into());
    }
    println!("# seogo does not change your system; run the command below yourself.");
    if cfg!(windows) {
        if install {
            println!("schtasks /Create /F /SC ONLOGON /RL LIMITED /TN \"{name}\" /TR \"\\\"{exe}\\\" --workspace \\\"{root}\\\" serve --http\"");
            println!("schtasks /Run /TN \"{name}\"");
        } else {
            println!("schtasks /End /TN \"{name}\"\nschtasks /Delete /F /TN \"{name}\"");
        }
    } else if cfg!(target_os = "macos") {
        let plist = format!("~/Library/LaunchAgents/dev.seogo.{name}.plist");
        if install {
            println!(
                "cat > {plist} <<'EOF'\n<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict>\n  <key>Label</key><string>dev.seogo.{name}</string>\n  <key>ProgramArguments</key><array><string>{exe}</string><string>--workspace</string><string>{root}</string><string>serve</string><string>--http</string></array>\n  <key>RunAtLoad</key><true/>\n  <key>KeepAlive</key><true/>\n</dict></plist>\nEOF\nlaunchctl load {plist}"
            );
        } else {
            println!("launchctl unload {plist} && rm {plist}");
        }
    } else {
        let unit = format!("~/.config/systemd/user/{name}.service");
        if install {
            println!(
                "mkdir -p ~/.config/systemd/user && cat > {unit} <<'EOF'\n[Unit]\nDescription=seogo MCP server ({root})\n\n[Service]\nExecStart={exe} --workspace {root} serve --http\nRestart=on-failure\n\n[Install]\nWantedBy=default.target\nEOF\nsystemctl --user daemon-reload && systemctl --user enable --now {name}"
            );
        } else {
            println!("systemctl --user disable --now {name} && rm {unit}");
        }
    }
    Ok(())
}

// ------------------------------------------------------------------ init

pub struct InitAnswers {
    pub preset: String,
    pub access: String,
    pub rooms: Vec<(String, String)>,
    pub confirm: bool,
    pub memory_backend: String,
    pub port: u16,
}

/// Generate a starter configuration from answers.
pub fn render_init(a: &InitAnswers) -> String {
    let mut s = String::from("# seogo configuration (generated by `seogo init`). See docs/DESIGN.md.\n\n[settings]\nutc_offset_hours = 0\n\n");
    match a.preset.as_str() {
        "personas" => s.push_str(
            "[[types]]\nname = \"person\"\nlabel = \"{name}\"\naliases = [\"name\", \"_name\"]\ndefault_docs = [\"PROFILE.md\"]\n[[types.sources]]\nkind = \"dirs\"\npattern = \"people/*\"\ndocs = [\"PROFILE.md\", \"NOTES.md\"]\nid = { from = \"name\" }\n[[types.sources.extract]]\nfield = \"name\"\ndoc = \"PROFILE.md\"\npattern = '^# (.+)$'\n\n",
        ),
        "wiki" => {}
        _ => s.push_str("[[types]]\nname = \"note\"\nlabel = \"{_stem}\"\naliases = [\"_stem\"]\ndefault_docs = [\"text\"]\n[[types.sources]]\nkind = \"files\"\npattern = \"notes/**/*.md\"\ndoc = \"text\"\nid = { from = \"stem\" }\n\n"),
    }
    let wiki_rw = a.access != "read-only";
    if a.preset == "wiki" {
        s.push_str(&format!(
            "[wiki]\npages = [\"wiki/**/*.md\"]\npage_dir = \"wiki/pages\"\nraw_dir = \"wiki/raw\"\nindex = \"wiki/index.md\"\nlog = \"wiki/log.md\"\nread_only = {}\nroots = [\"wiki/index.md\"]\n\n",
            !wiki_rw
        ));
    }
    if a.access != "read-only" && a.preset != "wiki" {
        let owner = if a.preset == "personas" { "person" } else { "note" };
        s.push_str(&format!(
            "[memory]\nbackend = \"{}\"\npath = \"{}\"\nread_only = false\nowner_types = [\"{owner}\"]\n\n",
            a.memory_backend,
            if a.memory_backend == "sqlite" { "memory.db" } else { "memories" }
        ));
    }
    if a.access == "full" {
        s.push_str("[write]\nenabled = true\n");
        if a.preset == "personas" {
            s.push_str("docs = { person = [\"PROFILE.md\", \"NOTES.md\"] }\n");
        }
        s.push('\n');
    }
    let default_role = match a.access.as_str() {
        "read-only" => "reader",
        _ => "member",
    };
    s.push_str(&format!("[permissions]\ndefault_role = \"{default_role}\"\n"));
    if !a.rooms.is_empty() {
        s.push_str("require_room = true\nroom_tokens_file = \"%APPDATA%/seogo/rooms.toml\"\n");
    }
    if a.confirm {
        s.push_str("confirm = [\"node_replace\", \"node_delete\", \"node_delete:purge\", \"resource_delete:purge\", \"page_archive\"]\n");
    }
    s.push_str("\n[[permissions.roles]]\nname = \"reader\"\ngroups = [\"read\"]\n\n[[permissions.roles]]\nname = \"member\"\ngroups = [\"read\", \"memory\"]\n\n[[permissions.roles]]\nname = \"editor\"\ngroups = [\"read\", \"memory\", \"persona\", \"resource\", \"wiki\"]\n");
    for (room, role) in &a.rooms {
        s.push_str(&format!("\n[[permissions.rooms]]\nroom = \"{}\"\nrole = \"{role}\"\n", room.replace('"', "")));
    }
    s.push_str(&format!("\n[server]\nport = {}\ntoken_file = \"%APPDATA%/seogo/token\"\n", a.port));
    s
}

fn ask(input: &mut dyn BufRead, output: &mut dyn std::io::Write, q: &str, default: &str) -> String {
    let _ = write!(output, "{q} [{default}]: ");
    let _ = output.flush();
    let mut line = String::new();
    let _ = input.read_line(&mut line);
    let t = line.trim();
    if t.is_empty() { default.to_string() } else { t.to_string() }
}

pub fn init_with(dir: &Path, input: &mut dyn BufRead, output: &mut dyn std::io::Write) -> Result<PathBuf, String> {
    let path = dir.join("seogo.toml");
    if path.exists() {
        return Err(format!("{} already exists; edit it instead", path.display()));
    }
    let _ = writeln!(output, "seogo init: answers can be changed later in seogo.toml.");
    let preset = ask(input, output, "What is this folder? notes | personas | wiki", "notes");
    let _ = writeln!(
        output,
        "Who may write?\n  read-only : nobody (safest default)\n  memory    : agents may add memories\n  full      : memories, nodes, resources and wiki (with roles)"
    );
    let access = ask(input, output, "access", "read-only");
    if !matches!(access.as_str(), "read-only" | "memory" | "full") {
        return Err(format!("unknown access level {access}"));
    }
    let mut rooms = Vec::new();
    let mut confirm = false;
    if access == "full" {
        let _ = writeln!(output, "Write access is granted per room (chat, client or agent) with a room token.");
        let r = ask(input, output, "Rooms that may write (comma-separated, empty = none)", "");
        for room in r.split(',').map(str::trim).filter(|x| !x.is_empty()) {
            rooms.push((room.to_string(), "editor".to_string()));
        }
        confirm = ask(input, output, "Require owner confirmation for deletes and full replaces? yes|no", "yes") == "yes";
    }
    let memory_backend = if access == "read-only" { "markdown".to_string() } else { ask(input, output, "Memory backend: markdown | sqlite", "markdown") };
    let port: u16 = ask(input, output, "HTTP port", "47821").parse().map_err(|_| "port must be a number".to_string())?;
    let text = render_init(&InitAnswers { preset, access, rooms: rooms.clone(), confirm, memory_backend, port });
    let cfg: crate::config::Config = toml::from_str(&text).map_err(|e| format!("generated config is invalid: {e}"))?;
    cfg.validate()?;
    std::fs::write(&path, text).map_err(|e| e.to_string())?;
    let _ = writeln!(output, "wrote {}", path.display());
    if !rooms.is_empty() {
        let _ = writeln!(output, "Issue room tokens with: seogo token --room <name>");
    }
    let _ = writeln!(output, "Next: seogo serve --http   then   seogo token   (prints the MCP URL)");
    Ok(path)
}

pub fn init_interactive(dir: &Path) -> Result<(), String> {
    let stdin = std::io::stdin();
    let mut lock = stdin.lock();
    let mut out = std::io::stdout();
    init_with(dir, &mut lock, &mut out).map(|_| ())
}
