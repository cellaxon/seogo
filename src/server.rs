//! MCP server (stdio or shared loopback HTTP), token, status, autostart
//! service commands and the interactive `seogo init`.
//!
//! The server never opens network connections; HTTP listens on 127.0.0.1
//! only and checks the Host header. It runs commands only when the owner
//! opts in: `[commit.schedule]` runs git, and hooks run only from the per-PC
//! local config (argv, no shell, in the workspace, with a timeout).

use crate::fail::{Fail, Kind};
use crate::memory::ListFilter;
use crate::perms::{self, Caller};
use crate::starter::{self, Starter};
use crate::store::{Workspace, going_on};
use crate::{catalog, files, keep, pictures, resources, tools, wiki, write};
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

/// Read the server token, or create it when (and only when) the file does
/// not exist. A file that cannot be read or does not hold a token
/// ([`perms::valid_token`]) is an error and is never replaced: it may be in
/// use, or not a token file at all.
pub fn load_or_create_token(token_file: &str) -> Result<String, String> {
    let path = perms::expand(token_file);
    let p = Path::new(&path);
    perms::refuse_link(p)?;
    let read = |p: &Path| -> Result<Option<String>, String> {
        match std::fs::read(p) {
            Ok(b) => {
                let t = std::str::from_utf8(&b).map(str::trim).unwrap_or("");
                if perms::valid_token(t) {
                    Ok(Some(t.to_string()))
                } else {
                    Err(format!("{path}: not a token (one line of 16 to 256 letters, digits, `-` or `_`); fix it or delete the file"))
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{path}: {e}")),
        }
    };
    if let Some(t) = read(p)? {
        return Ok(t);
    }
    let t = random_token();
    if perms::create_private(p, t.as_bytes())? {
        return Ok(t);
    }
    // someone else created it first: use theirs
    read(p)?.ok_or_else(|| format!("{path}: was created and removed again; retry"))
}

// ------------------------------------------------------------------ requests
//
// Conventions (every tool): the target is `id`, several targets are `ids`, a
// body is `text`; lists take `limit` and `offset`; large answers take
// `max_bytes` and say `truncated` with a `next` hint; writes take `dry_run`,
// `diff`, `confirm`, `room`, `room_token`, `actor` and `request_id`. Unknown arguments are
// refused.

thread_local! {
    /// The identity a read tool runs under: set by `call_tool` from the
    /// connection binding for the duration of one call on its worker thread.
    static READ_WHO: std::cell::RefCell<Option<Who>> = const { std::cell::RefCell::new(None) };
}

/// Default answer size: fits the tool-output limits of common MCP clients.
pub const DEFAULT_MAX_BYTES: usize = 40_000;

#[derive(Debug, Default, Clone)]
pub struct Who {
    pub room: Option<String>,
    pub room_token: Option<String>,
    pub actor: Option<String>,
}

/// A write request: the given fields plus the common write arguments.
macro_rules! write_req {
    ($(#[$m:meta])* pub struct $name:ident { $($body:tt)* }) => {
        $(#[$m])*
        #[derive(Debug, Deserialize, schemars::JsonSchema)]
        #[serde(deny_unknown_fields)]
        pub struct $name {
            $($body)*
            /// Show what would change instead of writing.
            #[serde(default)]
            pub dry_run: bool,
            /// With dry_run: include full diffs (default: a summary per file).
            #[serde(default)]
            pub diff: bool,
            /// Code from the dry run, for gated operations (after the owner approved).
            #[serde(default)]
            pub confirm: Option<String>,
            /// Chat room name. May be bound by the connection (X-Seogo-Room header or
            /// per-room URL); if given here it must match.
            #[serde(default)]
            pub room: Option<String>,
            /// The room's token (`seogo token --room <name>`). It stays in the conversation
            /// log: it prevents mistakes, it is not a security boundary.
            #[serde(default)]
            pub room_token: Option<String>,
            /// Who is writing (person or agent name), recorded in the audit log.
            #[serde(default)]
            pub actor: Option<String>,
            /// A number you choose for this write. After a lost answer repeat the
            /// same request with it: nothing is written twice.
            #[serde(default)]
            #[allow(dead_code)]
            pub request_id: Option<String>,
        }
        impl $name {
            fn who(&self) -> Who {
                Who { room: self.room.clone(), room_token: self.room_token.clone(), actor: self.actor.clone() }
            }
        }
    };
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Empty {}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GuideReq {
    /// about, daily, where, check, interview, world, connect, person, room, members, rules, memory, private, personal, photos (pictures of people), keeper, care, nightly or other-pc; none: what is there and what to do next.
    pub topic: Option<String>,
    /// Language the user speaks (en, ko).
    pub lang: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NodeGetReq {
    /// One node: id or alias (partial names are matched; several matches are an error with candidates:
    /// give `type` or one candidate's id).
    #[serde(default)]
    pub id: Option<String>,
    /// Several nodes by id or alias.
    #[serde(default)]
    pub ids: Vec<String>,
    /// Type of the node(s): needed when an id or name is shared by several types.
    #[serde(default, rename = "type")]
    pub ty: Option<String>,
    /// Instead of ids: all nodes of `type` matching this filter, e.g. {"status": "active", "team": {"in": ["01"]}}.
    #[serde(default)]
    pub filter: Option<Value>,
    /// Only these fields (then no doc list and no relations unless `docs` is given).
    #[serde(default)]
    pub fields: Vec<String>,
    /// Docs to include in full (default for one node: the type's default docs).
    #[serde(default)]
    pub docs: Vec<String>,
    #[serde(default)]
    #[schemars(range(min = 1, max = 1000))]
    pub limit: Option<usize>,
    /// Lists: skip this many nodes. One node with one doc: start the doc text at this byte.
    #[serde(default)]
    pub offset: Option<usize>,
    #[serde(default)]
    pub max_bytes: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NodeQueryReq {
    #[serde(rename = "type")]
    pub ty: String,
    /// Short form: {"status": "active", "team": ["a", "b"]} (all must hold; a list means "in").
    /// Long form: {"all": [{"field": "status", "eq": "active"}, {"any": [...]}, {"not": {...}}]};
    /// operators eq, ne, in, matches (regex), exists, contains.
    #[serde(default)]
    pub filter: Option<Value>,
    #[serde(default)]
    pub fields: Vec<String>,
    #[serde(default)]
    #[schemars(range(min = 1, max = 1000))]
    pub limit: Option<usize>,
    #[serde(default)]
    pub offset: Option<usize>,
    #[serde(default)]
    pub max_bytes: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NodeSearchReq {
    /// Terms; every term must match.
    pub text: String,
    #[serde(default, rename = "type")]
    pub ty: Option<String>,
    /// Filter on the matching nodes (as in node_get).
    #[serde(default)]
    pub filter: Option<Value>,
    #[serde(default)]
    #[schemars(range(min = 1, max = 1000))]
    pub limit: Option<usize>,
    #[serde(default)]
    pub offset: Option<usize>,
    #[serde(default)]
    pub max_bytes: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NodeRelatedReq {
    /// Start node: id or alias (partial names are matched; several matches are an error with candidates).
    pub id: String,
    /// Type of the start node (needed when its id or name is shared by several types).
    #[serde(default, rename = "type")]
    pub ty: Option<String>,
    /// Relation name (outgoing edges); "<-name" follows it backwards. Default: all relations, both directions.
    #[serde(default)]
    pub relation: Option<String>,
    /// Steps to follow (1-10, default 1).
    #[serde(default)]
    pub depth: Option<usize>,
    /// Only return nodes of this type (the walk still passes through other types). Default: all types.
    #[serde(default)]
    pub related_type: Option<String>,
    #[serde(default)]
    #[schemars(range(min = 1, max = 1000))]
    pub limit: Option<usize>,
    #[serde(default)]
    pub offset: Option<usize>,
    #[serde(default)]
    pub max_bytes: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ContextBundleReq {
    /// Bundle name (see workspace_types).
    pub name: String,
    /// Target node id or alias (e.g. a room name).
    pub id: String,
    /// The message you are about to answer: the person it calls speaks, and their
    /// texts come with the room. When it asks everyone: several people, where the
    /// room allows it. When it calls nobody: whom the workspace has for that.
    #[serde(default, rename = "for")]
    pub message: Option<String>,
    /// The people who will speak, when you know them (then `for` is not looked at).
    #[serde(default)]
    pub ids: Vec<String>,
    /// This many members at random: besides `ids`, or when `for` calls nobody.
    #[serde(default)]
    pub pick: Option<usize>,
    /// Leave out what you still see in this conversation: "room:<code>" from its Room
    /// card (the room's document, the rules, the lines about people; they come again
    /// when they changed) and ids of people. Not after a summary.
    #[serde(default)]
    pub have: Vec<String>,
    /// Optional extra docs to include.
    #[serde(default)]
    pub include: Vec<String>,
    /// "full" (default): the text, in parts of at most max_bytes. "toc": only the
    /// sections with their offsets and sizes, to load the needed ones. "size": only
    /// how large the text is and what takes the room (rules, docs, memories, ...).
    #[serde(default)]
    pub mode: Option<String>,
    /// Keep only the latest N memories per member, besides those the workspace always shows.
    #[serde(default)]
    pub recent_memories: Option<usize>,
    /// Start at this byte of the full text (from the previous part's hint).
    #[serde(default)]
    pub offset: Option<usize>,
    /// Part size (default 40000; 0 = no limit).
    #[serde(default)]
    pub max_bytes: Option<usize>,
}

write_req! {
    pub struct MemoryAddReq {
        /// Owner node: exact id or alias.
        pub id: String,
        /// One fact, one line.
        pub text: String,
        #[serde(default)]
        pub tags: Vec<String>,
        /// Date of the fact (YYYY-MM-DD); default today.
        #[serde(default)]
        pub date: Option<String>,
        /// Optional expiry date for temporary facts.
        #[serde(default)]
        pub expires: Option<String>,
    }
}

write_req! {
    pub struct MemoryUpdateReq {
        /// Memory id.
        pub id: String,
        pub text: String,
    }
}

write_req! {
    pub struct FlushReq {}
}

write_req! {
    pub struct MemoryForgetReq {
        /// Memory id.
        pub id: String,
        pub reason: String,
        /// Delete it for good, with its older texts and the copies seogo made.
        /// Only for the memory of a private owner; the reason is not kept.
        #[serde(default)]
        pub purge: bool,
    }
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MemoryListReq {
    /// Owner node id or alias (default: every owner).
    #[serde(default)]
    pub id: Option<String>,
    /// "active" (default), "archived" or "all".
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub tag: Option<String>,
    /// Only entries dated on/after this YYYY-MM-DD.
    #[serde(default)]
    pub since: Option<String>,
    #[serde(default)]
    #[schemars(range(min = 1, max = 1000))]
    pub limit: Option<usize>,
    #[serde(default)]
    pub offset: Option<usize>,
    #[serde(default)]
    pub max_bytes: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MemorySearchReq {
    pub text: String,
    /// Owner node id or alias.
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub include_archived: bool,
    #[serde(default)]
    #[schemars(range(min = 1, max = 1000))]
    pub limit: Option<usize>,
    #[serde(default)]
    pub offset: Option<usize>,
    #[serde(default)]
    pub max_bytes: Option<usize>,
}

write_req! {
    pub struct NodeCreateReq {
        #[serde(rename = "type")]
        pub ty: String,
        /// Fields of the new node (e.g. name, team, role, slug). `id` is assigned when omitted.
        pub fields: Map<String, Value>,
        /// Doc name -> full text (overrides templates).
        #[serde(default)]
        pub docs: Map<String, Value>,
        /// Effective date (YYYY-MM-DD) when the change took effect earlier; default today.
        #[serde(default)]
        pub date: Option<String>,
    }
}

write_req! {
    pub struct NodeUpdateReq {
        /// Exact id or alias.
        pub id: String,
        #[serde(default, rename = "type")]
        pub ty: Option<String>,
        /// Changed fields (or, with replace=true, every field).
        #[serde(default)]
        pub fields: Map<String, Value>,
        /// Doc name -> full new text.
        #[serde(default)]
        pub docs: Map<String, Value>,
        /// Replace every field instead of changing some (gated when configured).
        #[serde(default)]
        pub replace: bool,
        /// Effective date (YYYY-MM-DD) when the change took effect earlier; default today.
        #[serde(default)]
        pub date: Option<String>,
    }
}

write_req! {
    pub struct NodeRenameReq {
        /// Who gets another name, all in one call (up to 20; two who swap names must be together).
        pub changes: Vec<crate::rename::Change>,
        /// Numbers of the places in `choose` to change too, or "all" or "none".
        #[serde(default)]
        pub choose: Option<Value>,
        /// Files, folders and memory ids that stay as they are.
        #[serde(default)]
        pub skip: Vec<String>,
        /// Records of the past to change as well: paths, or "dated" for all of them.
        #[serde(default)]
        pub past: Vec<String>,
        /// "memory": change only the memories on this PC, by a change of the name that came from another PC.
        #[serde(default)]
        pub scope: Option<String>,
        /// The user says that every other PC has synced (or has a seogo that moves files outside git): go on where the answer asked for that.
        #[serde(default)]
        pub old_pcs: bool,
        /// Go on in the long lists of the answer.
        #[serde(default)]
        pub offset: Option<usize>,
    }
}

write_req! {
    pub struct KeeperReq {
        /// The new keeper: exact id or alias of a person who works now.
        pub id: String,
    }
}

write_req! {
    pub struct NodeEndReq {
        /// Exact id or alias.
        pub id: String,
        #[serde(default, rename = "type")]
        pub ty: Option<String>,
        pub reason: String,
        /// Really delete files instead of archiving (only where configured; always gated).
        #[serde(default)]
        pub purge: bool,
        /// Effective date (YYYY-MM-DD) when the change took effect earlier; default today.
        #[serde(default)]
        pub date: Option<String>,
    }
}

write_req! {
    pub struct NodeRestoreReq {
        /// Exact id or alias.
        pub id: String,
        #[serde(default, rename = "type")]
        pub ty: Option<String>,
        #[serde(default)]
        pub fields: Map<String, Value>,
        /// Effective date (YYYY-MM-DD) when the change took effect earlier; default today.
        #[serde(default)]
        pub date: Option<String>,
    }
}

write_req! {
    pub struct NodeSuspendReq {
        /// Exact id or alias.
        pub id: String,
        #[serde(default, rename = "type")]
        pub ty: Option<String>,
        #[serde(default)]
        pub reason: String,
        /// Effective date (YYYY-MM-DD) when the change took effect earlier; default today.
        #[serde(default)]
        pub date: Option<String>,
    }
}

write_req! {
    pub struct ResourceRegisterReq {
        /// Owner node: exact id or alias. Only with `catalog` it may be left out.
        #[serde(default)]
        pub id: Option<String>,
        pub kind: String,
        /// Workspace-relative path (link kinds). A folder or a pattern like
        /// "photos/ada/*cafe*" registers many at once: up to 500 a call, `left` says how many remain.
        #[serde(default)]
        pub path: Option<String>,
        /// Which files of a folder or pattern: "image", "video", "audio" or "pdf". Without it those the kind has already, else images.
        #[serde(default)]
        pub media: Option<String>,
        /// A small picture that others made of the file, e.g. of a video: its path. For many files a pattern: "{dir}/thumbs/{stem}.webp".
        #[serde(default)]
        pub preview: Option<String>,
        /// Name of a catalog: register the files it lists, for the owners it names.
        #[serde(default)]
        pub catalog: Option<String>,
        /// Values for the fields of the kind (workspace_types: resource_kinds), e.g. {"scene": "cafe"}.
        #[serde(default)]
        pub fields: Map<String, Value>,
        /// A new file to keep a copy of (kinds with mode copy or `keeps`): workspace-relative, or absolute inside `[resources] import_roots`.
        #[serde(default)]
        pub source: Option<String>,
        /// A short name for the file of a kept picture; else the name of the original.
        #[serde(default)]
        pub name: Option<String>,
        /// What it shows.
        #[serde(default)]
        pub text: String,
        /// true: you opened the picture (of a video: looked at stills of all of it) and `text` is what it shows.
        #[serde(default)]
        pub checked: bool,
        /// Up to 20 pictures to keep at once, instead of source; id and fields count for those without their own.
        #[serde(default)]
        pub pictures: Vec<PictureReq>,
    }
}

/// One of the pictures to keep.
#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PictureReq {
    pub source: String,
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub checked: bool,
    #[serde(default)]
    pub fields: Map<String, Value>,
}

write_req! {
    pub struct ResourceUpdateReq {
        /// Resource id.
        #[serde(default)]
        pub id: Option<String>,
        /// Up to 500 resource ids: the same change for all of them, in one write.
        #[serde(default)]
        pub ids: Vec<String>,
        /// New description.
        #[serde(default)]
        pub text: Option<String>,
        /// Changed values of the fields of the kind.
        #[serde(default)]
        pub fields: Map<String, Value>,
        /// Path of a small picture of the file, as in resource_register; with `ids` a pattern. "" takes it away.
        #[serde(default)]
        pub preview: Option<String>,
        /// "active" brings an archived file back.
        #[serde(default)]
        pub status: Option<String>,
        /// Path of the file that takes its place. A copied file is replaced; of a photo or video that seogo keeps, the new one is kept and the old one archived (new id).
        #[serde(default)]
        pub replace_with: Option<String>,
        /// What is new in the picture's description, put behind it as a new line (instead of text).
        #[serde(default)]
        pub add: Option<String>,
        /// true: you opened the picture and the description is of what it shows. Leave it out for what the user told you.
        #[serde(default)]
        pub checked: bool,
        /// `description_sha` of the description you read; needed once a description is checked.
        #[serde(default)]
        pub expect_sha: Option<String>,
    }
}

write_req! {
    pub struct ResourceDeleteReq {
        /// Resource id.
        pub id: String,
        pub reason: String,
        #[serde(default)]
        pub purge: bool,
    }
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ResourceListReq {
    /// Owner node id or alias.
    #[serde(default)]
    pub id: Option<String>,
    /// A kind of registered files, or the name of a catalog, e.g. of photos (workspace_types lists them).
    #[serde(default)]
    pub kind: Option<String>,
    /// Conditions on the fields, e.g. {"scene": "cafe", "team": {"contains": "Dev"}}.
    #[serde(default, rename = "where")]
    pub filter: Option<Value>,
    /// Words of the description or the fields: files that have all of them (`matches`), the first 10.
    #[serde(default)]
    pub text: Option<String>,
    /// Only pictures without a description (none), whose file changed since (changed), or with a good one (done).
    #[serde(default)]
    pub describe: Option<String>,
    /// true: also the descriptions that each file had before (`descriptions`).
    #[serde(default)]
    pub history: bool,
    /// This many files at random (1 to 20), not those picked lately.
    #[serde(default)]
    pub pick: Option<usize>,
    /// active (default), archived, purged or all.
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    #[schemars(range(min = 1, max = 1000))]
    pub limit: Option<usize>,
    #[serde(default)]
    pub offset: Option<usize>,
    #[serde(default)]
    pub max_bytes: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct IdReq {
    pub id: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WikiPageGetReq {
    /// Page path, title or file name.
    pub id: String,
    /// Start the page text at this byte (from the previous answer's hint).
    #[serde(default)]
    pub offset: Option<usize>,
    #[serde(default)]
    pub max_bytes: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WikiPageListReq {
    #[serde(default)]
    pub prefix: Option<String>,
    #[serde(default)]
    #[schemars(range(min = 1, max = 1000))]
    pub limit: Option<usize>,
    #[serde(default)]
    pub offset: Option<usize>,
    #[serde(default)]
    pub max_bytes: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WikiLintReq {
    /// Max items per category (default 50).
    #[serde(default)]
    #[schemars(range(min = 1, max = 1000))]
    pub limit: Option<usize>,
}

write_req! {
    pub struct WikiPageCreateReq {
        pub title: String,
        /// Page body (seogo writes the front matter and the `# title` line).
        pub text: String,
        /// File name without `.md`; default: from the title.
        #[serde(default)]
        pub slug: Option<String>,
        /// A `[[wiki.areas]]` path: create the page under that area's page_dir
        /// (default: `[wiki] page_dir`).
        #[serde(default)]
        pub area: Option<String>,
        /// Subfolder under the page_dir, e.g. `business` or `a/b`. No `..`, no
        /// absolute path.
        #[serde(default)]
        pub dir: Option<String>,
        /// Extra front matter keys after `title` and `updated`: strings,
        /// numbers, booleans or lists of those, e.g. {"kind": "research",
        /// "authors": ["00000049"]}.
        #[serde(default)]
        pub frontmatter: Option<serde_json::Map<String, Value>>,
    }
}

fn default_true() -> bool {
    true
}

write_req! {
    pub struct WikiPageUpdateReq {
        /// Page path, title or file name.
        pub id: String,
        /// Full new page text, or only the body with body_only.
        pub text: String,
        /// The page's sha256 from wiki_page_get: refused if the page changed
        /// since (the error names the current sha256).
        #[serde(default)]
        pub expect_sha: Option<String>,
        /// Keep the page's front matter and replace only the body after it.
        #[serde(default)]
        pub body_only: bool,
        /// Set front matter `updated` to today (default true; only when the
        /// page has front matter).
        #[serde(default = "default_true")]
        pub refresh_updated: bool,
    }
}

write_req! {
    pub struct WikiPageArchiveReq {
        /// Page path, title or file name.
        pub id: String,
        pub reason: String,
    }
}

write_req! {
    pub struct WriteResolveReq {
        /// Which one: the `op` from the list or from wiki_page_get's `conflict`.
        #[serde(default)]
        pub op: Option<String>,
        /// `person`, `seogo` or `text`.
        #[serde(default)]
        pub keep: Option<String>,
        /// The full new text of the page, with keep=`text`.
        #[serde(default)]
        pub text: Option<String>,
    }
}

write_req! {
    pub struct UndoReq {
        /// The write to undo: the `request_id` in its answer. None: list the last
        /// writes of this room.
        #[serde(default)]
        pub id: Option<String>,
    }
}

write_req! {
    pub struct WikiPageMoveReq {
        /// Page path, title or file name.
        pub id: String,
        /// Subfolder under the page_dir to move to, e.g. `business/2026`
        /// (none: the page_dir itself). No `..`, no absolute path.
        #[serde(default)]
        pub dir: Option<String>,
        /// A `[[wiki.areas]]` path: move under that area's page_dir.
        #[serde(default)]
        pub area: Option<String>,
        /// New file name without `.md` (default: keep the current one).
        #[serde(default)]
        pub slug: Option<String>,
        /// The page's sha256 from wiki_page_get: refused if the page changed
        /// since (the error names the current sha256).
        #[serde(default)]
        pub expect_sha: Option<String>,
    }
}

write_req! {
    pub struct WikiIngestReq {
        pub title: String,
        pub text: String,
        #[serde(default)]
        pub source_url: Option<String>,
    }
}

// ------------------------------------------------------------------ answers

/// Compact JSON, with what there is to say about names that were asked for.
fn ok(mut v: Value) -> Result<String, String> {
    let names = crate::names::noted();
    if let Some(o) = v.as_object_mut().filter(|_| !names.is_empty()) {
        o.insert("name_note".into(), json!(names.join("; ")));
    }
    Ok(serde_json::to_string(&v).unwrap())
}

/// An error as `{"error": {"code", "message", "hint"}}`.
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
    } else if has(&["not approved yet", "approval "]) {
        ("approval_required", "show the dry run to the owner; the owner runs `seogo approve <code>` in a terminal; then call again with confirm")
    } else if has(&["may not use", "room token", "room_token", "need `room`", "need `actor`", "differs from the identity"]) {
        ("permission_denied", "check room, room_token and actor; a room's token comes from `seogo token --room <name>`")
    } else if has(&["conflict:"]) {
        ("conflict", "the target changed since it was read; read it again and retry")
    } else if has(&[crate::txn::HELD]) {
        ("busy", "close the file in the program that has it open (an editor, a backup, a viewer), then send the same request again")
    } else if has(&["no space left", "not enough space", "os error 112)", "disk full", "database or disk is full"]) {
        ("unavailable", "the disk of this PC is full and nothing was written: tell the user, free some space, then send the same request again")
    } else if has(&["protected path"]) {
        ("forbidden_path", "this path is never written by seogo tools")
    } else if has(&["timed out"]) {
        ("busy", "another write is running; retry shortly (the message names the lock file)")
    } else if has(&["matches several", "ambiguous", "did you mean"]) {
        ("ambiguous", "give `type`, or use the exact id (node_search shows types and ids)")
    } else if has(&["no page matches", "nothing matches", "not found", "has the id or alias", "no node", "unknown bundle", "unknown type", "unknown resource"])
        || m.starts_with("no ")
    {
        ("not_found", "use node_search to find the exact id")
    } else if has(&["disabled", "read_only", "read-only", "not configured", "is not writable"]) {
        ("unavailable", "this workspace does not allow it (see workspace_types and the config)")
    } else if has(&["verification failed"]) {
        ("check_failed", "nothing was written because the workspace checks fail with this change; fix the input")
    } else {
        ("invalid_argument", "see the tool's input schema and description")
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

fn fail(e: String) -> String {
    error_json(&e)
}

/// A lookup error: an ambiguous one adds its own hint and the candidates
/// (`{type, id, label, status}`) to the error object.
fn fail_lookup(e: crate::bundle::LookupError) -> String {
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
fn tool_error(message: &str) -> rmcp::model::CallToolResponse {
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
fn unlisted(mut v: Value, tool: &str) -> Result<String, String> {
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
fn sections(text: &str) -> Vec<Value> {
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
fn dry_view(mut v: Value, diff: bool) -> Value {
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

// ------------------------------------------------------------------ server

/// Whether this call of a write tool only lists or shows something.
pub fn only_shows(tool: &str, args: &Map<String, Value>) -> bool {
    crate::resolve::only_shows(tool, args.get("keep")) || crate::undo::only_shows(tool, args.get("id"))
}

/// The permission group of a write tool.
fn write_group(tool: &str) -> &'static str {
    match tool.split('_').next().unwrap_or("") {
        "memory" => "memory",
        "resource" => "resource",
        "wiki" | "write" => "wiki",
        "workspace" => perms::WORKSPACE,
        _ => "persona",
    }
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
    Answer(rmcp::model::CallToolResponse),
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
        Seogo { ws, hooks, tool_router: Self::tool_router(), log: None, via: "stdio", client: None, source: "mcp", accept: crate::accept::LIMIT, forward: None }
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
            let group = write_group(name);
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
        description = "What this workspace is and how to use and change it with the user, step by step: what comes next, or a topic such as the interview of a new workspace, the world, people, rooms, rules, memory, pictures of people, the keeper, connecting agents, committing. Call it before you answer when the user asks what seogo is, wants to set up or change something, or says \"let's do the interview\". Changes nothing.",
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
        description = "Everything a room or session needs, as one text instead of reading files: call it to prepare the room, and again with ids before you write as someone whose texts you do not have. Parts of at most max_bytes (default 40000) end with a hint for the next offset; mode=\"toc\" lists the sections to load only the needed ones; recent_memories=N keeps the latest N memories per member. Pass the message you answer as `for`: seogo finds who speaks.",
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
            have: &r.have,
            choice: None,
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
        ok(crate::saver::for_agent(crate::saver::flush_here(&self.ws, false, None)))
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
        description = "Register a file (image, document ...), or a folder of images or videos, as resources of a node (id = owner). To keep a photo the user gives you: look at it, then source, text and checked=true in one call; the original stays. To choose or sort pictures of people with the user, call workspace_guide(topic=\"photos\") first. Of a `single` kind (e.g. a portrait) the new one takes the place of the one before, which is archived. Files are referenced by path, never returned as binary.",
        annotations(read_only_hint = false, destructive_hint = false, open_world_hint = false)
    )]
    fn resource_register(&self, Parameters(r): Parameters<ResourceRegisterReq>) -> Result<String, String> {
        let c = self.auth("resource", None, &r.who(), true).map_err(fail)?;
        let o = Self::opts(&c, "resource_register", r.dry_run, &r.confirm, &None);
        let many = |from| {
            let m = resources::Many { owner: r.id.as_deref(), kind: &r.kind, from, description: &r.text, fields: &r.fields };
            resources::register_some(&self.ws, &m, resources::Which { media: r.media.as_deref(), preview: r.preview.as_deref() }, &o, resources::READING)
        };
        let keeps = || self.ws.config().is_ok_and(|c| c.resources.as_ref().is_some_and(|rc| rc.kinds.iter().any(|k| k.name == r.kind && k.mode == "link")));
        if r.checked && (r.catalog.is_some() || r.path.as_ref().is_some_and(|p| resources::is_many(&self.ws, p))) {
            return Err(fail("checked is for one picture or video at a time".into()));
        }
        if r.media.is_some() && !(r.catalog.is_some() || r.path.as_ref().is_some_and(|p| resources::is_many(&self.ws, p))) {
            return Err(fail("media is for a folder or a pattern as path".into()));
        }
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
                let p = keep::Picture { owner: id, source, name, description: &r.text, checked: r.checked, fields: &r.fields, preview, instead: None };
                keep::keep(&self.ws, &r.kind, &[p], false, &o, resources::READING)
            }
            (Some(name), None, None, _) => many(resources::From::Catalog(name)),
            (Some(_), ..) => Err("catalog: give no path and no source with it".into()),
            (None, Some(path), None, _) if resources::is_many(&self.ws, path) => many(resources::From::Files(path)),
            (None, _, _, None) => Err("give the owner as `id`".into()),
            (None, path, source, Some(id)) => {
                let a = write::RegisterArgs { owner: id, kind: &r.kind, path: path.as_deref(), source: source.as_deref(), description: &r.text };
                write::resource_register_as(&self.ws, &a, &write::Also { fields: Some(&r.fields), checked: r.checked, preview: r.preview.as_deref() }, &o)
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
        description = "Resources (absolute paths, whether the file is on this PC) by owner (id), kind and status; with kind also by their fields (where), by words of their descriptions (text), or some at random (pick). Speak of a picture by its description and do not open the file then; \"show me\" means a line ![](absolute_path) of a picture in your answer (a video: see `next`). Only one with `describe` is to be opened first, see `next` in the answer. When the user wants to sort their pictures of people or go on with that, call workspace_guide(topic=\"photos\") instead.",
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
        let reach = tokio::task::spawn_blocking(move || client::call(&ws, &name, &sent_args, client::Caller::Stdio, wait)).await;
        let failed = |text: String| Handed::Failed(rmcp::model::CallToolResult::error(vec![rmcp::model::ContentBlock::text(text)]).into());
        match reach.unwrap_or_else(|e| Ok(Reach::Silent { sent: true, why: e.to_string() })) {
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
                Handed::Answer(if is_error { rmcp::model::CallToolResult::error(content) } else { rmcp::model::CallToolResult::success(content) }.into())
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

    /// Run a write tool, at most once per `request_id` ([`crate::requests`]).
    fn write_once(
        &self,
        mut request: rmcp::model::CallToolRequestParams,
        context: rmcp::service::RequestContext<rmcp::RoleServer>,
        handle: &tokio::runtime::Handle,
    ) -> Result<rmcp::model::CallToolResponse, rmcp::ErrorData> {
        use crate::requests::{Request, Start, start};
        use rmcp::model::{CallToolResponse, CallToolResult, ContentBlock};
        let run = |request| handle.block_on(self.tool_router.call(rmcp::handler::server::tool::ToolCallContext::new(self, request, context)));
        let args = request.arguments.get_or_insert_with(Default::default);
        // saving again is right: an old answer would say nothing about now
        if only_shows(&request.name, args) || args.get("dry_run") == Some(&Value::Bool(true)) || request.name == crate::saver::FLUSH {
            return run(request);
        }
        let Some(id) = args.get("request_id").and_then(Value::as_str) else {
            // every answer has a number: it is the one to undo the write with
            let own = crate::requests::Own::new();
            let mut r = run(request);
            if let Ok(CallToolResponse::Complete(res)) = &mut r
                && res.is_error != Some(true)
                && let Some(Ok(mut v)) = res.content.first().and_then(|c| c.as_text()).map(|t| serde_json::from_str::<Value>(&t.text))
                && v.is_object()
                // nothing was written yet
                && v.get("confirmation_required").is_none()
            {
                v["request_id"] = json!(own.0);
                res.content = vec![ContentBlock::text(v.to_string())];
            }
            return r;
        };
        match Request::new(id, &request.name, args).map_err(Fail::from).and_then(|r| start(&self.ws, &r)) {
            Err(e) if request.name == crate::undo::TOOL && e.is(Kind::Reused) => {
                Ok(tool_error(&format!("{e}. The number of the write to undo goes in `id`; request_id is a new number for the undo")))
            }
            Err(e) => Ok(tool_error(&e.text)),
            Ok(Start::Done(answer)) => Ok(match self.may_repeat(&request.name, args) {
                Ok(()) => CallToolResult::success(vec![ContentBlock::text(answer)]).into(),
                Err(e) => tool_error(&e),
            }),
            Ok(Start::Run(ticket)) => {
                if request.name == "memory_add" && args.get("date").is_none_or(Value::is_null) {
                    args.insert("date".into(), json!(ticket.date));
                }
                let r = run(request);
                match r {
                    Ok(CallToolResponse::Complete(mut res)) => {
                        let text: String = res.content.iter().filter_map(|c| c.as_text()).map(|t| t.text.as_str()).collect();
                        res.content = vec![ContentBlock::text(ticket.finish(res.is_error == Some(true), &text))];
                        Ok(CallToolResponse::Complete(res))
                    }
                    r => {
                        ticket.finish(true, "");
                        r
                    }
                }
            }
        }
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
        self.auth(write_group(tool), s("type").as_deref(), &who, true).map(|_| ())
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
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Seogo {
    /// Run the tool ([`Seogo::run_tool`]) and log the call when logging is on.
    async fn call_tool(
        &self,
        request: rmcp::model::CallToolRequestParams,
        context: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> Result<rmcp::model::CallToolResponse, rmcp::ErrorData> {
        let start = std::time::Instant::now();
        let ts = crate::util::now_rfc3339();
        let failed = match self.hand_on(&request).await {
            Handed::Answer(r) => return Ok(r),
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

// ------------------------------------------------------------------ run

/// Per-user state folder for instance locks and request numbers
/// ($SEOGO_STATE_DIR overrides; `local::isolate_state` overrides both, as
/// `<dir>/state`).
pub(crate) fn state_dir() -> PathBuf {
    if let Some(d) = crate::local::state_override() {
        return d.join("state");
    }
    std::env::var("SEOGO_STATE_DIR").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from(perms::expand("%LOCALAPPDATA%/seogo")))
}

/// The name of this workspace (its resolved root) in the state folder.
pub fn instance_key(root: &Path) -> String {
    format!("{:016x}", crate::util::fnv64(root.to_string_lossy().as_bytes()))
}

fn instance_paths(ws: &Workspace) -> (PathBuf, PathBuf) {
    let h = instance_key(&ws.root);
    (state_dir().join(format!("{h}.lock")), state_dir().join(format!("{h}.json")))
}

/// What the state folder says about the HTTP server of a workspace.
pub(crate) enum Running {
    No,
    Port(u16),
    /// The instance lock is held, but nothing says on which port.
    Unknown,
}

/// Look for the HTTP server that runs for this workspace on this PC (it holds
/// the instance lock). The port may be an old one while a server starts.
pub(crate) fn running(ws: &Workspace) -> Running {
    let (lock_path, info_path) = instance_paths(ws);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(1);
    loop {
        let Ok(f) = std::fs::OpenOptions::new().read(true).write(true).open(&lock_path) else { return Running::No };
        // shared, so that two commands that look do not take each other for a server
        if f.try_lock_shared().is_ok() {
            drop(crate::txn::Locked::of(f));
            return Running::No;
        }
        let info: Value = std::fs::read_to_string(&info_path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
        if let Some(p) = info["port"].as_u64().and_then(|p| u16::try_from(p).ok()) {
            return Running::Port(p);
        }
        // it is starting or stopping
        if std::time::Instant::now() >= until {
            return Running::Unknown;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

pub fn run(ws: Workspace, http: bool, port: Option<u16>) -> Result<(), String> {
    run_with(ws, http, port, false)
}

/// Largest MCP or HTTP request body accepted (bytes).
pub const MAX_BODY: usize = 4 * 1024 * 1024;

/// Refuse requests whose Host is not this loopback server (DNS rebinding).
fn host_ok(headers: &axum::http::HeaderMap, port: u16) -> bool {
    let Some(h) = headers.get(axum::http::header::HOST).and_then(|v| v.to_str().ok()) else { return false };
    let h = h.to_ascii_lowercase();
    ["127.0.0.1", "localhost", "[::1]"].iter().any(|n| h == *n || h == format!("{n}:{port}"))
}

/// Refuse cross-origin requests (MCP Streamable HTTP: servers must check
/// Origin). A request without Origin (not from a browser) is fine; a browser
/// request must come from this loopback server's own origin.
pub fn origin_ok(headers: &axum::http::HeaderMap, port: u16) -> bool {
    let Some(o) = headers.get(axum::http::header::ORIGIN) else { return true };
    let Ok(o) = o.to_str() else { return false };
    let o = o.trim().trim_end_matches('/').to_ascii_lowercase();
    ["127.0.0.1", "localhost", "[::1]"].iter().any(|h| o == format!("http://{h}:{port}") || (port == 80 && o == format!("http://{h}")))
}

/// `Authorization: Bearer <token>`; the scheme is case-insensitive (RFC 9110).
pub fn bearer_ok(headers: &axum::http::HeaderMap, token: &str) -> bool {
    headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .is_some_and(|(_, t)| perms::same_secret(t.trim(), token))
}

pub(crate) fn already_running(root: &Path) -> String {
    format!("a seogo server is already running for {} (see `seogo status`)", crate::util::display_path(root))
}

/// `direct`: a stdio server that never hands calls to the HTTP server.
pub fn run_with(ws: Workspace, http: bool, port: Option<u16>, direct: bool) -> Result<(), String> {
    crate::writer::set_role(if http { "the HTTP server" } else { "a stdio server" });
    if !http {
        return serve(ws, port, direct, None);
    }
    let root = ws.root.clone();
    let mut attempt = crate::service::Attempt::begin(&root)?;
    let secrets = ws.config().map(|c| crate::setup::secrets(&c)).unwrap_or_default();
    let r = serve(ws, port, direct, Some(&mut attempt));
    attempt.end(&r, &secrets);
    r
}

/// `attempt`: serve over HTTP, and say there when the port is open.
fn serve(ws: Workspace, port: Option<u16>, direct: bool, attempt: Option<&mut crate::service::Attempt>) -> Result<(), String> {
    #[cfg(feature = "fault-injection")]
    if attempt.is_some() {
        // a test that is ended in the middle leaves no server behind
        if let Some(test) = crate::txn::fault::number("SEOGO_TEST_ENDS_WITH").and_then(|p| u32::try_from(p).ok()) {
            std::thread::spawn(move || {
                while crate::update::servers::alive(test) {
                    std::thread::sleep(std::time::Duration::from_secs(1));
                }
                std::process::exit(1);
            });
        }
        let told = crate::txn::fault::program();
        std::thread::sleep(std::time::Duration::from_millis(told["slow_start_ms"].as_u64().unwrap_or(0)));
        let not_here = told["fails_in"].as_str().is_some_and(|f| ws.root.file_name().is_some_and(|n| n == f));
        // `fails_once`: the next start works
        let before = || std::fs::File::create_new(state_dir().join("failed-once")).is_err();
        if not_here && !(told["fails_once"] == true && before()) {
            return Err("this version does not start here".into());
        }
    }
    let http = attempt.is_some();
    keep::sweep(&ws.root);
    let cfg = ws.config()?;
    // commands come only from this PC's local config, never from the repository
    let hooks = crate::local::load(&ws.root)?.hooks;
    if !cfg.hooks.on_change.is_empty() || !cfg.hooks.on_commit.is_empty() || !cfg.hooks.on_conflict.is_empty() {
        eprintln!("seogo: [hooks] in the workspace config is ignored; put hooks in {}", crate::util::display_path(&crate::local::path(&ws.root)));
    }
    let port = port.unwrap_or(cfg.server.port);
    // next to a running HTTP server, what waits for a writer is that server's
    let second = !http && !matches!(running(&ws), Running::No);
    // finish transactions a crash left behind (only when writes are on)
    if cfg.write.enabled && !second {
        // a journal seogo will not act on blocks writes (each write reports
        // it), not reading
        match crate::txn::recover(&ws.root, &cfg.write.audit_log, &crate::write::protected_paths(&ws, &cfg)) {
            Ok(done) => {
                for r in done {
                    eprintln!("seogo: recovered transaction {r}");
                }
            }
            Err(e) => eprintln!("seogo: {e}"),
        }
    }
    if cfg.write.enabled
        && !second
        && let Some(n) = crate::moves::tidy(&ws, std::time::Duration::ZERO)
    {
        eprintln!("seogo: {n}");
    }
    let ws = Arc::new(ws);
    let log = crate::calllog::CallLog::open_default().map(Arc::new);
    // warm up (fails fast on a broken config)
    ws.snapshot()?;
    ws.memory()?;
    // answered writes: accepted by this server from now on, or left by the last one
    let accept = crate::saver::Settings::for_workspace(&ws.root)?;
    let saves = http && (accept.is_some() || crate::accept_place::mark(&ws.root).map_or(true, |m| m.is_some()));
    // memory entries `seogo memory add` queued while it could not write
    let no_queue = second || cfg.memory.as_ref().is_none_or(|m| m.read_only);
    let queued = move |ws: &Workspace| {
        if no_queue || crate::pending::files(&ws.root).is_empty() {
            return;
        }
        let r = crate::pending::apply(ws);
        eprintln!(
            "seogo: pending memory entries: {} written, {} already there, {} failed, {} left",
            r["applied"].as_array().map_or(0, Vec::len),
            r["duplicates"].as_array().map_or(0, Vec::len),
            r["failed"].as_array().map_or(0, Vec::len),
            r["left"]
        );
    };
    if !saves {
        queued(&ws);
    }
    // outside changes are applied in the background (falls back to a check
    // on every call where folders cannot be watched)
    crate::watch::start(&ws, log.clone());
    crate::undo::sweep_from_now_on();
    if http {
        match crate::panel::install::refresh(&ws) {
            Ok(w) if w.is_empty() => {}
            Ok(w) => eprintln!("seogo: the panel of people has the files of this version now: {}", w.join(", ")),
            Err(e) => eprintln!("seogo: the panel of people: {e}"),
        }
    }
    crate::page::let_go_when_idle(&ws);
    let last_lines = log.clone();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().map_err(|e| e.to_string())?;
    if !http {
        let ws_end = ws.clone();
        let res = rt.block_on(async move {
            use rmcp::ServiceExt;
            let svc = Seogo::with_hooks(ws, hooks).with_log(log).forwarding(!direct).serve(rmcp::transport::stdio()).await.map_err(|e| e.to_string())?;
            // the client closing stdin, Ctrl+C or a stop signal all end here
            tokio::select! {
                r = svc.waiting() => { r.map_err(|e| e.to_string())?; }
                _ = shutdown_signal() => {}
            }
            Ok(())
        });
        // memory changes still held in memory go to the file before exit
        ws_end.close_memory();
        settle(&last_lines);
        return res;
    }
    let (lock_path, info_path) = instance_paths(&ws);
    std::fs::create_dir_all(state_dir()).map_err(|e| e.to_string())?;
    // a command that looks whether a server runs holds the lock for a moment, and
    // one that has ended may still have it on a busy PC
    let before = std::fs::read_to_string(&info_path).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
    let before = before.and_then(|v| u32::try_from(v["pid"].as_u64()?).ok());
    let wait = match before {
        Some(p) if !crate::update::servers::alive(p) => crate::service::LET_GO,
        _ => std::time::Duration::from_millis(500),
    };
    let Ok(lock) = crate::txn::lock_file(&lock_path, wait) else {
        return Err(already_running(&ws.root));
    };
    let token = load_or_create_token(&cfg.server.token_file)?;
    let started = crate::util::now_rfc3339();
    let info = json!({"pid": std::process::id(), "port": port, "workspace": crate::util::display_path(&ws.root), "started": started});
    crate::util::replace_file(&info_path, info.to_string().as_bytes())?;
    if saves {
        let accepting = accept.is_some();
        let settings = accept.unwrap_or_default();
        match crate::saver::Saver::start(&ws, settings.clone(), accepting) {
            Ok(s) if accepting => eprintln!("seogo: writes are answered from {}", crate::util::display_path(&s.mark.log)),
            Ok(_) => {}
            // nothing is written past answered writes: `accept::writer`
            Err(e) => {
                eprintln!("seogo: writes are not answered early yet; this is tried again: {e}");
                crate::saver::Saver::start_later(&ws, settings, accepting, e, queued);
            }
        }
        queued(&ws);
    }
    let ws_flush = ws.clone();
    let res = rt.block_on(async move {
        use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager};
        let ws2 = ws.clone();
        let hooks2 = hooks.clone();
        let log2 = log.clone();
        let (ws5, hooks3, log3) = (ws.clone(), hooks.clone(), log.clone());
        let service = StreamableHttpService::new(
            move || Ok(Seogo::with_hooks(ws2.clone(), hooks2.clone()).with_log(log2.clone())),
            Arc::new(LocalSessionManager::default()), StreamableHttpServerConfig::default());
        let ws3 = ws.clone();
        let health = move || {
            let ws = ws3.clone();
            let started = started.clone();
            async move {
                // file reads run off the async threads
                let root = crate::util::display_path(&ws.root);
                let ws_watch = ws.watcher().cloned();
                let saver = crate::saver::health(&ws);
                let snap = tokio::task::spawn_blocking(move || ws.snapshot().map(|s| (s.graph.nodes.len(), s.load_ms as u64, s.loaded_at.clone(), ws.memory_sync_status())))
                    .await
                    .unwrap_or_else(|e| Err(format!("health check failed: {e}")));
                let (ok, detail, sync) = match snap {
                    Ok((nodes, ms, at, sync)) => (true, json!({"nodes": nodes, "load_ms": ms, "loaded_at": at}), sync),
                    Err(e) => (false, json!({"error": e}), None),
                };
                let watch = ws_watch.as_ref().map(|w| w.status());
                let mut v = json!({"ok": ok, "name": "seogo", "version": crate::util::version(), "workspace": root, "pid": std::process::id(), "started": started, "graph": detail, "watch": watch});
                if let Some(p) = crate::priority::status() {
                    v["priority"] = p;
                }
                if let Some(s) = sync {
                    v["memory_sync"] = s;
                }
                if let Some(w) = saver {
                    v["writes"] = w;
                }
                axum::Json(v)
            }
        };
        let ws4 = ws.clone();
        let bundle = move |axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>| {
            let ws = ws4.clone();
            async move {
                use axum::response::IntoResponse;
                match tokio::task::spawn_blocking(move || bundle_endpoint(&ws, &q).into_response()).await {
                    Ok(r) => r,
                    Err(e) => (axum::http::StatusCode::INTERNAL_SERVER_ERROR, format!("bundle failed: {e}")).into_response(),
                }
            }
        };
        let call = move |axum::Json(c): axum::Json<CliCall>| {
            let seogo = Seogo::with_hooks(ws5.clone(), hooks3.clone()).with_log(log3.clone());
            call_endpoint(seogo, c)
        };
        let ws6 = ws.clone();
        let panel = move |axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>| {
            use axum::response::IntoResponse;
            let ws = ws6.clone();
            async move {
                match tokio::task::spawn_blocking(move || panel_endpoint(&ws, &q).into_response()).await {
                    Ok(r) => r,
                    Err(e) => (axum::http::StatusCode::INTERNAL_SERVER_ERROR, format!("panel failed: {e}")).into_response(),
                }
            }
        };
        // proves to a command that this is the server, before it sends its token
        let hello_token = token.clone();
        let hello = move |axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>| {
            use axum::response::IntoResponse;
            let r = match q.get("nonce").filter(|n| perms::valid_token(n)) {
                Some(n) => axum::Json(json!({"proof": crate::client::proof(&hello_token, n, port)})).into_response(),
                None => (axum::http::StatusCode::BAD_REQUEST, "nonce is required").into_response(),
            };
            std::future::ready(r)
        };
        // the same endpoints with the token in an Authorization: Bearer header
        let bearer_token = token.clone();
        let bearer = axum::Router::new()
            .route("/health", axum::routing::get(health.clone()))
            .route("/bundle", axum::routing::get(bundle.clone()))
            .route("/call", axum::routing::post(call))
            // (only with the header: no address with the token in it)
            .route("/panel", axum::routing::get(panel))
            .nest_service("/mcp", service.clone())
            .route_layer(axum::middleware::from_fn(move |req: axum::extract::Request, next: axum::middleware::Next| {
                let ok = bearer_ok(req.headers(), &bearer_token);
                async move {
                    use axum::response::IntoResponse;
                    if ok { next.run(req).await } else { (axum::http::StatusCode::UNAUTHORIZED, "missing or wrong bearer token").into_response() }
                }
            }));
        if !perms::valid_token(&token) {
            return Err("the server token is not a valid token".into());
        }
        let app = axum::Router::new()
            .route("/hello", axum::routing::get(hello))
            .route(&format!("/health/{token}"), axum::routing::get(health))
            .route(&format!("/bundle/{token}"), axum::routing::get(bundle))
            .nest_service(&format!("/mcp/{token}"), service)
            .merge(bearer)
            .layer(axum::extract::DefaultBodyLimit::max(MAX_BODY))
            .layer(axum::middleware::from_fn(move |req: axum::extract::Request, next: axum::middleware::Next| {
                let host = host_ok(req.headers(), port);
                let origin = origin_ok(req.headers(), port);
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
                    } else if !origin {
                        (axum::http::StatusCode::FORBIDDEN, "cross-origin requests are refused").into_response()
                    } else if too_big {
                        (axum::http::StatusCode::PAYLOAD_TOO_LARGE, "request body too large").into_response()
                    } else {
                        next.run(req).await
                    }
                }
            }));
        // always: each tick reads the config, so a schedule turned on later runs too
        crate::schedule::start(ws.clone(), hooks.clone());
        if let Some(s) = cfg.commit.schedule.as_ref().filter(|s| s.enabled) {
            eprintln!("seogo: daily commit scheduled at {}", s.at);
        }
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.map_err(|e| format!("127.0.0.1:{port}: {e}"))?;
        if let Some(a) = attempt {
            a.serving(port);
        }
        eprintln!("seogo serving {} on http://127.0.0.1:{port}/mcp/<token> (token in {})", crate::util::display_path(&ws.root), perms::expand(&cfg.server.token_file));
        let ws_end = ws.clone();
        let (saved, all_saved) = tokio::sync::oneshot::channel::<()>();
        let served = axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                shutdown_signal().await;
                // write memory changes at once: what is open may still be
                // cut off when it takes too long
                let _ = tokio::task::spawn_blocking(move || {
                    if let Some(s) = ws_end.saver() {
                        s.stop(&ws_end, SAVE_AT_END);
                    }
                    ws_end.close_memory()
                })
                .await;
                let _ = saved.send(());
            })
            .into_future();
        // an MCP client keeps a stream open for as long as it runs, so the
        // server cannot wait for its clients to go
        let cut = async {
            match all_saved.await {
                Ok(()) => tokio::time::sleep(ANSWER_AT_END).await,
                Err(_) => std::future::pending().await,
            }
        };
        tokio::select! {
            r = served => r.map_err(|e| e.to_string()),
            () = cut => Ok(()),
        }
    });
    // ends the connections that are left, and waits for a call that still writes.
    // One that takes longer is undone or finished by the next start, as after a kill
    rt.shutdown_timeout(CALL_AT_END);
    ws_flush.close_memory();
    settle(&last_lines);
    let _ = std::fs::remove_file(&info_path);
    drop(lock);
    res
}

fn csv(s: Option<&String>) -> Vec<String> {
    s.map(|x| x.split(',').map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect()).unwrap_or_default()
}

/// How long a server that is asked to end goes on saving answered writes. The
/// next one saves what is left.
const SAVE_AT_END: std::time::Duration = std::time::Duration::from_secs(30);

/// After that, how long calls that run may still answer, and connections stay open.
const ANSWER_AT_END: std::time::Duration = std::time::Duration::from_secs(3);

/// How long a call that is in the middle of its work may then go on.
const CALL_AT_END: std::time::Duration = std::time::Duration::from_secs(5);

/// Whether a workspace folder, as a client or a server wrote it, is this one.
pub(crate) fn serves(ws: &Workspace, folder: &str) -> bool {
    match Path::new(folder).canonicalize() {
        Ok(p) => p == ws.root,
        // what `/health` says of a folder on a network share (`UNC\server\share`) is no path
        // that opens. (It stays as it is: names of tasks are made of it, and logs have it)
        Err(_) => folder == crate::util::display_path(&ws.root),
    }
}

/// The body of `POST /call`: one tool call of the command line or a stdio server.
#[derive(Deserialize)]
pub(crate) struct CliCall {
    workspace: String,
    /// The config file of the command: it may set other permissions.
    config: String,
    tool: String,
    args: Map<String, Value>,
    /// What the `source` of a memory entry starts with ("cli" for `seogo memory add`).
    #[serde(default)]
    source: String,
    /// "stdio" for a stdio server, else the command line.
    #[serde(default)]
    client: String,
}

/// `POST /call` (bearer token): run one tool as `seogo call` does in its own
/// process, with the same permissions, and answer
/// `{"seogo": version, "is_error": bool, "text": answer}`.
async fn call_endpoint(mut seogo: Seogo, c: CliCall) -> axum::response::Response {
    use axum::http::StatusCode;
    use axum::response::IntoResponse;
    if !serves(&seogo.ws, &c.workspace) {
        return (StatusCode::CONFLICT, "this server serves another workspace").into_response();
    }
    if Path::new(&c.config).canonicalize().ok() != seogo.ws.config_path.canonicalize().ok() {
        return (StatusCode::PRECONDITION_FAILED, "this server uses another config file").into_response();
    }
    // asked by the commands that need the files to be complete, not by an agent:
    // whoever has the server's token may
    if c.tool == crate::saver::FLUSH && c.client != "stdio" {
        let stop = c.args.get("stop") == Some(&json!(true));
        // a part of it: the command says how far it is, and asks for the next
        let part = (c.args.get("part") == Some(&json!(true))).then(|| crate::saver::Further::of(&c.args));
        return match tokio::task::spawn_blocking(move || crate::saver::flush_here(&seogo.ws, stop, part)).await {
            Ok(v) => axum::Json(json!({"seogo": crate::util::version(), "is_error": false, "text": v.to_string()})).into_response(),
            Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
        };
    }
    (seogo.via, seogo.client) = ("http", Some(if c.client == "stdio" { "stdio" } else { "cli" }));
    if c.source == "cli" {
        seogo.source = "cli";
    }
    // a task of its own: it goes on, and is logged, when the client is gone
    match tokio::spawn(async move { call_in_process(seogo, &c.tool, Value::Object(c.args)).await }).await {
        Ok(Ok((is_error, text))) => axum::Json(json!({"seogo": crate::util::version(), "is_error": is_error, "text": text})).into_response(),
        Ok(Err(e)) => (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// GET /bundle/<token>?name=&target=&people=&include=&workspace= (plain text).
fn bundle_endpoint(ws: &Workspace, q: &std::collections::HashMap<String, String>) -> (axum::http::StatusCode, String) {
    use axum::http::StatusCode;
    if q.get("workspace").is_some_and(|w| !serves(ws, w)) {
        return (StatusCode::CONFLICT, "this server serves another workspace".into());
    }
    let (Some(name), Some(target)) = (q.get("name"), q.get("target")) else {
        return (StatusCode::BAD_REQUEST, "name and target are required".into());
    };
    let render = || going_on(|| tools::bundle(ws, name, target, &csv(q.get("people")), &csv(q.get("include"))));
    let waiting = || ws.watcher().filter(|w| w.active()).map_or(0, |w| w.pending());
    let before = loaded_at(ws);
    let mut r = render();
    // as in `run_tool`: a new room's file may be among the waiting changes
    if r.is_err() && changed_since(ws, &before) {
        r = render();
    }
    match r {
        Ok(t) => match ws.trouble() {
            Some(why) => (StatusCode::OK, stale_text(&t, waiting(), &loaded_at(ws), Some(&why))),
            None => (StatusCode::OK, t),
        },
        Err(e) => match waiting() {
            0 => (StatusCode::UNPROCESSABLE_ENTITY, e),
            n => (StatusCode::UNPROCESSABLE_ENTITY, format!("{e} ({})", stale_hint(n))),
        },
    }
}

/// The people and rooms for [`crate::panel`].
fn panel_endpoint(ws: &Workspace, q: &std::collections::HashMap<String, String>) -> (axum::http::StatusCode, String) {
    use axum::http::StatusCode;
    if q.get("workspace").is_some_and(|w| !serves(ws, w)) {
        return (StatusCode::CONFLICT, "this server serves another workspace".into());
    }
    let want = crate::panel::Want { group: q.get("group").cloned(), picture: q.get("picture").cloned() };
    match going_on(|| crate::panel::people(ws, &want)) {
        Ok(v) => (StatusCode::OK, v.to_string()),
        Err(e) => (StatusCode::UNPROCESSABLE_ENTITY, e),
    }
}

/// Ask a running HTTP server for its health (plain HTTP over loopback).
pub fn status(ws: &Workspace) -> Result<i32, String> {
    let cfg = ws.config()?;
    let (_, info_path) = instance_paths(ws);
    let read_info = || -> Value { std::fs::read_to_string(&info_path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null) };
    let mut port = read_info()["port"].as_u64().map(|p| p as u16).unwrap_or(cfg.server.port);
    let token = match std::fs::read_to_string(perms::expand(&cfg.server.token_file)) {
        Ok(t) => t.trim().to_string(),
        Err(_) => {
            println!("{}", json!({"running": false, "reason": "no token file yet (run `seogo token`)"}));
            return Ok(1);
        }
    };
    let ask =
        |port| crate::client::get_with_token(port, &token, &format!("/health/{token}"), std::time::Duration::from_secs(2), std::time::Duration::from_secs(10));
    let mut answer = ask(port);
    #[cfg(feature = "fault-injection")]
    if crate::txn::fault::number("SEOGO_TEST_STATUS_EARLY").is_some() {
        answer = Err("the test asked before the port was open".into());
    }
    // a server that has just begun to serve opened its port after the question
    if answer.is_err() && crate::service::seen(&ws.root).is_some_and(|s| s.alive && s.says["state"] == "serving") {
        port = read_info()["port"].as_u64().map_or(port, |p| p as u16);
        answer = ask(port);
    }
    match answer {
        Ok((200, body)) => {
            println!("{}", body.trim());
            Ok(0)
        }
        Ok((code, _)) => {
            println!("{}", json!({"running": false, "port": port, "error": format!("HTTP {code} (another program or a different token)")}));
            Ok(1)
        }
        Err(e) => {
            let mut v = json!({"running": false, "port": port, "error": e});
            if let Some(s) = crate::service::seen(&ws.root) {
                v["starting"] = json!(s.reading());
                v["last_start"] = s.says;
            }
            println!("{v}");
            Ok(1)
        }
    }
}

/// Print (never run) the command that starts the server at login.
pub fn service(ws: &Workspace, sub: &str) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe = exe.to_string_lossy();
    let root = ws.root.to_string_lossy().trim_start_matches(r"\\?\").to_string();
    let name = crate::util::task_name(&ws.root);
    let install = sub == "install";
    if !install && sub != "uninstall" {
        return Err("service install|uninstall".into());
    }
    println!("# seogo does not change your system; run the command below yourself.");
    if cfg!(windows) {
        // PowerShell, for this user only: no administrator rights needed
        let task =
            crate::setup::WindowsTask { name: &name, exe: &exe, workspace: &root, args: &["serve", "--http"], trigger: crate::setup::WindowsTrigger::Logon };
        println!("# in PowerShell (a standard user is enough):");
        if install {
            for l in task.script_lines() {
                println!("{l}");
            }
            println!("Start-ScheduledTask -TaskName '{name}'");
        } else {
            println!("Stop-ScheduledTask -TaskName '{name}' -ErrorAction SilentlyContinue\nUnregister-ScheduledTask -TaskName '{name}' -Confirm:$false");
        }
    } else {
        let unit = crate::service::Unit { name, exe: exe.to_string(), workspace: root, env: crate::service::folders() };
        println!("{}", crate::service::by_hand(&unit, install)?);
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
    /// The time zone of the dates in this workspace.
    pub utc_offset_hours: i32,
    /// With the preset `personas`: the first person and room.
    pub starter: Option<Starter>,
}

/// Answers given as options of `seogo init`; only the others are asked for.
#[derive(Default, Clone)]
pub struct InitOptions {
    pub preset: Option<String>,
    pub starter: Option<String>,
    pub lang: Option<String>,
    pub access: Option<String>,
    pub personal: Option<String>,
    pub world: Option<String>,
    pub world_name: Option<String>,
    pub world_facts: Option<String>,
    pub user: Option<String>,
    pub call: Option<String>,
    pub private: Option<String>,
    pub rooms: Option<String>,
    pub confirm: Option<String>,
    pub memory: Option<String>,
    pub port: Option<String>,
}

/// Generate a starter configuration from answers.
pub fn render_init(a: &InitAnswers) -> String {
    let mut s = format!(
        "# seogo configuration (generated by `seogo init`). See docs/config.md.\nschema_version = 1\n\n[settings]\n# the time zone for dates, as this PC had it\nutc_offset_hours = {}\n\n",
        a.utc_offset_hours
    );
    match a.preset.as_str() {
        "personas" if a.starter.is_some() => s.push_str(&a.starter.as_ref().map(Starter::config).unwrap_or_default()),
        "personas" => s.push_str(
            "[[types]]\nname = \"person\"\nlabel = \"{name}\"\naliases = [\"name\", \"_name\"]\ndefault_docs = [\"PROFILE.md\"]\n[[types.sources]]\nkind = \"dirs\"\npattern = \"people/*\"\n# PROFILE.md: only what every answer needs, short (voice, character, what never to do).\n# NOTES.md: everything else (background, interests, past work); agents read it when an answer needs it.\ndocs = [\"PROFILE.md\", \"NOTES.md\"]\nid = { from = \"name\" }\n[[types.sources.extract]]\nfield = \"name\"\ndoc = \"PROFILE.md\"\npattern = '^# (.+)$'\n# One line each, to choose who speaks: \"- Role: ...\" and \"- Voice: ...\" in PROFILE.md.\n[[types.sources.extract]]\nfield = \"role\"\ndoc = \"PROFILE.md\"\npattern = '^- Role:\\s*(.+)$'\n[[types.sources.extract]]\nfield = \"voice\"\ndoc = \"PROFILE.md\"\npattern = '^- Voice:\\s*(.+)$'\n\n# Agents answer as these people. `enabled = false` turns that off.\n[persona]\ntypes = [\"person\"]\n\n",
        ),
        "wiki" => {}
        _ => s.push_str("[[types]]\nname = \"note\"\nlabel = \"{_stem}\"\naliases = [\"_stem\"]\ndefault_docs = [\"text\"]\n[[types.sources]]\nkind = \"files\"\npattern = \"notes/**/*.md\"\ndoc = \"text\"\nid = { from = \"stem\" }\n\n"),
    }
    // the wiki preset has no memory store: only full access writes it
    let wiki_rw = a.access == "full";
    if a.preset == "wiki" {
        s.push_str(&format!(
            "[wiki]\npages = [\"wiki/**/*.md\"]\npage_dir = \"wiki/pages\"\nraw_dir = \"wiki/raw\"\nindex = \"wiki/index.md\"\nlog = \"wiki/log.md\"\nread_only = {}\nroots = [\"wiki/index.md\"]\n\n",
            !wiki_rw
        ));
    }
    if a.access != "read-only" && a.preset != "wiki" {
        let owners = match a.preset.as_str() {
            "personas" if a.starter.as_ref().is_some_and(|s| s.remembers) => "\"person\", \"world\"",
            "personas" => "\"person\"",
            _ => "\"note\"",
        };
        s.push_str(&format!(
            "[memory]\nbackend = \"{}\"\npath = \"{}\"\nread_only = false\nowner_types = [{owners}]\n\n",
            a.memory_backend,
            if a.memory_backend == "sqlite" { "memory.db" } else { "memories" }
        ));
    }
    if a.starter.is_some() {
        s.push_str(&format!(
            "[write]\nenabled = {}\ndocs = {{ person = [\"PROFILE.md\", \"NOTES.md\"], room = [\"ROOM.md\"], rule = [\"RULE.md\"] }}\n[write.templates.person]\n\"PROFILE.md\" = \"templates/person/PROFILE.md\"\n\"NOTES.md\" = \"templates/person/NOTES.md\"\n[write.templates.room]\n\"ROOM.md\" = \"templates/room/ROOM.md\"\n\n",
            a.access == "full"
        ));
    } else if a.access == "full" {
        s.push_str("[write]\nenabled = true\n");
        if a.preset == "personas" {
            s.push_str("docs = { person = [\"PROFILE.md\", \"NOTES.md\"] }\n");
        }
        s.push('\n');
    }
    // with rooms, writes beyond memories come through a room token; without
    // rooms (one person on one PC) the default role is the writer
    let default_role = match a.access.as_str() {
        "read-only" => "reader",
        "full" if a.rooms.is_empty() => "editor",
        _ => "member",
    };
    s.push_str(&format!("[permissions]\ndefault_role = \"{default_role}\"\n"));
    if !a.rooms.is_empty() {
        // room tokens: a file of this workspace in the per-user config folder (the default)
        s.push_str("require_room = true\n");
    }
    if a.confirm {
        s.push_str("confirm = [\"node_update:replace\", \"node_end\", \"node_end:purge\", \"resource_delete:purge\", \"wiki_page_archive\"]\n");
    }
    s.push_str("\n[[permissions.roles]]\nname = \"reader\"\ngroups = [\"read\"]\n\n[[permissions.roles]]\nname = \"member\"\ngroups = [\"read\", \"memory\"]\n\n[[permissions.roles]]\nname = \"editor\"\ngroups = [\"read\", \"memory\", \"persona\", \"resource\", \"wiki\"");
    // hands over the job of the keeper; only a first person makes one
    s.push_str(if a.starter.is_some() { ", \"workspace\"]\n" } else { "]\n" });
    for (room, role) in &a.rooms {
        s.push_str(&format!("\n[[permissions.rooms]]\nroom = \"{}\"\nrole = \"{role}\"\n", room.replace('"', "")));
    }
    // token_file defaults to a file of this workspace in the per-user config folder
    s.push_str(&format!("\n[server]\nport = {}\n", a.port));
    s
}

/// The `.seogo/setup.toml` of a workspace that has none: `seogo setup` starts the
/// server, creates the tokens of the rooms that write, and keeps AGENTS.md current.
fn render_setup(rooms: &[String], port: u16) -> String {
    let rooms: Vec<toml::Value> = rooms.iter().map(|r| toml::Value::from(r.replace('"', ""))).collect();
    format!(
        "# How a PC is set up for this folder: `seogo setup` shows the plan, `seogo setup --apply` carries it out.\n# No secrets and no paths of one PC here. See docs/config.md.\nschema_version = 1\n# older versions cannot read this folder\nmin_seogo = \"{}\"\n# rooms that need a token on every PC\nrooms = {}\n\n[server]\nport = {port}\n# start the HTTP server at login\nautostart = true\n\n# keep seogo's sections of the agent instructions current\n[agents]\nfile = \"AGENTS.md\"\n",
        crate::setup::OLDEST_SEOGO,
        toml::Value::from(rooms),
    )
}

/// `seogo init` in a folder that is a workspace already (a clone): the
/// `.seogo/setup.toml` it needs and does not have.
pub fn missing_setup(ws: &Workspace) -> Result<Option<String>, String> {
    if ws.root.join(crate::setup::SETUP_FILE).exists() {
        return Ok(None);
    }
    let cfg = ws.config()?;
    let rooms: Vec<String> = cfg.permissions.rooms.iter().map(|r| r.room.clone()).collect();
    Ok(Some(render_setup(&rooms, cfg.server.port)))
}

/// Write what [`missing_setup`] showed.
pub fn write_setup(ws: &Workspace, text: &str) -> Result<(), String> {
    let mut new = starter::New::default();
    new.file(&ws.root, crate::setup::SETUP_FILE, text.as_bytes())
}

/// The questions of `seogo init`.
struct Questions<'a> {
    input: &'a mut dyn BufRead,
    output: &'a mut dyn std::io::Write,
    /// The input is over: nobody answers any more.
    ended: bool,
}

impl InitOptions {
    /// Whether something was said about a new workspace.
    pub fn given(&self) -> bool {
        let InitOptions { preset, starter, lang, access, personal, world, world_name, world_facts, user, call, private, rooms, confirm, memory, port } = self;
        [preset, starter, lang, access, personal, world, world_name, world_facts, user, call, private, rooms, confirm, memory, port].iter().any(|o| o.is_some())
    }
}

impl Questions<'_> {
    fn say(&mut self, text: &str) {
        let _ = writeln!(self.output, "{text}");
    }

    /// The option when it was given, else what a person answers.
    fn ask(&mut self, given: &Option<String>, q: &str, default: &str) -> String {
        if let Some(v) = given {
            return v.trim().to_string();
        }
        let _ = match default {
            "" if q.ends_with('?') => write!(self.output, "{q} "),
            "" => write!(self.output, "{q}: "),
            _ => write!(self.output, "{q} [{default}]: "),
        };
        let _ = self.output.flush();
        let mut line = String::new();
        self.ended = self.input.read_line(&mut line).unwrap_or(0) == 0;
        let t = line.trim();
        if t.is_empty() { default.to_string() } else { t.to_string() }
    }

    /// [`Questions::ask`] until `read` takes the answer. A wrong option is an
    /// error at once, and so is a wrong answer when nobody gives another one.
    fn until<T>(&mut self, given: &Option<String>, q: &str, default: &str, read: impl Fn(String) -> Result<T, String>) -> Result<T, String> {
        let mut wrong: Option<String> = None;
        loop {
            let answer = self.ask(given, q, default);
            if let Some(e) = wrong.filter(|_| self.ended) {
                return Err(e);
            }
            match read(answer) {
                Err(e) if given.is_none() => {
                    self.say(&e);
                    wrong = Some(e);
                }
                r => return r,
            }
        }
    }

    fn choose(&mut self, given: &Option<String>, what: &str, q: &str, default: &str, known: &[&str]) -> Result<String, String> {
        self.until(given, q, default, |a| one_of(what, a, known))
    }

    fn yes(&mut self, given: &Option<String>, q: &str, default: &str) -> Result<bool, String> {
        self.until(given, &format!("{q} yes|no"), default, |a| match a.to_lowercase().as_str() {
            "yes" | "y" => Ok(true),
            "no" | "n" => Ok(false),
            other => Err(format!("answer yes or no, not {other:?}: {q}")),
        })
    }
}

fn one_of(what: &str, value: String, known: &[&str]) -> Result<String, String> {
    if known.contains(&value.as_str()) { Ok(value) } else { Err(format!("unknown {what} {value} (known: {})", known.join(", "))) }
}

pub fn init_with(dir: &Path, input: &mut dyn BufRead, output: &mut dyn std::io::Write) -> Result<PathBuf, String> {
    init_options(dir, &InitOptions::default(), input, output)
}

/// `seogo init`: ask what the options leave open, then write. `seogo.toml` comes
/// last, and what was written before a failure is taken back: `init` refuses a
/// folder that has a `seogo.toml`, so it must be there only when all is there.
pub fn init_options(dir: &Path, o: &InitOptions, input: &mut dyn BufRead, output: &mut dyn std::io::Write) -> Result<PathBuf, String> {
    let path = dir.join("seogo.toml");
    if path.exists() {
        return Err(format!("{} already exists; edit it instead", path.display()));
    }
    let mut q = Questions { input, output, ended: false };
    let answers = init_answers(dir, o, &mut q)?;
    let text = render_init(&answers);
    let cfg: crate::config::Config = toml::from_str(&text).map_err(|e| format!("generated config is invalid: {e}"))?;
    cfg.validate()?;

    let mut new = starter::New::default();
    let said = match init_write(dir, &answers, &text, cfg.settings.utc_offset_hours, &mut new) {
        Ok(said) => said,
        Err(e) => {
            new.undo();
            return Err(e);
        }
    };
    said.iter().for_each(|l| q.say(l));
    // the rules for the database and for private memory have to be there before
    // somebody adds the whole folder to git
    let rules = || crate::setup::ensure_blocks_in(&Workspace::open(dir, None)?, &[".gitignore".into()]);
    if cfg.memory.is_some()
        && let Err(e) = rules()
    {
        q.say(&format!(".gitignore has no rules for the memory store yet: {e}"));
    }
    if let Some(s) = &answers.starter {
        remember_world(dir, s).iter().for_each(|l| q.say(l));
    }
    Ok(path)
}

fn init_answers(dir: &Path, o: &InitOptions, q: &mut Questions) -> Result<InitAnswers, String> {
    q.say("seogo init: answers can be changed later in seogo.toml.");
    let empty = starter::is_empty(dir);
    let proposed = if empty { "personas" } else { "notes" };
    let preset = q.choose(&o.preset, "preset", "What is this folder? notes | personas | wiki", proposed, &["notes", "personas", "wiki"])?;
    let mut starter = if preset == "personas" { init_starter(dir, o, q)? } else { None };
    q.say(
        "Who may write?\n  read-only : nobody (safest)\n  memory    : agents may add memories\n  full      : memories, nodes, resources and wiki (with roles)",
    );
    if let Some(s) = &starter {
        q.say(&format!("With full, {} can add people and rooms for you. So can every other agent that is connected to this server.", s.name()));
    }
    let access = q.until(&o.access, "access", if starter.is_some() { "full" } else { "read-only" }, |a| {
        if preset == "wiki" && a == "memory" {
            return Err("the wiki preset has no memory store: choose read-only or full".into());
        }
        one_of("access level", a, &["read-only", "memory", "full"])
    })?;
    // writing is never turned on when there was nobody to say so
    let access = if q.ended && o.access.is_none() { "read-only".to_string() } else { access };
    match &mut starter {
        Some(s) => {
            (s.remembers, s.writes) = (access != "read-only", access == "full");
            init_rest(s, o, q)?;
        }
        None if o.personal.is_some() => {
            return Err("--personal writes a rule for the first person and all who come after, and here nobody is put in; `seogo guide personal` says how to add the rule by hand".into());
        }
        None if world_options(o) => {
            return Err("--world, --world-name, --world-facts, --user and --call go with a first person, and here nobody is put in".into());
        }
        None if o.private.is_some() => {
            return Err(
                "--private writes a rule for the first person and all who come after, and here nobody is put in; `seogo guide private` says how to set it up"
                    .into(),
            );
        }
        None => {}
    }
    let mut rooms = Vec::new();
    let mut confirm = false;
    // a first person comes with few questions: the usual answers, unless an option says otherwise
    let first = starter.is_some();
    let usual = |given: &Option<String>, answer: &str| given.clone().or_else(|| first.then(|| answer.to_string()));
    if access == "full" {
        if starter.is_none() {
            q.say("Write access is granted per room (chat, client or agent) with a room token.");
        }
        let r = q.until(&usual(&o.rooms, ""), "Rooms that may write (names, comma-separated; empty = none)", "", |a| match a.to_lowercase().as_str() {
            "yes" | "y" | "no" | "n" => Err(format!("give the names of the rooms, not {a:?}")),
            _ => Ok(a),
        })?;
        for room in r.split(',').map(str::trim).filter(|x| !x.is_empty()) {
            rooms.push((room.to_string(), "editor".to_string()));
        }
        // the keeper is asked for changes in the first room
        if let Some(home) = starter.as_ref().map(Starter::room).filter(|h| !rooms.is_empty() && !rooms.iter().any(|(r, _)| r == h)) {
            rooms.insert(0, (home.to_string(), "editor".to_string()));
        }
        if let Some(s) = &mut starter {
            s.tokens = !rooms.is_empty();
        }
        confirm = q.yes(&usual(&o.confirm, "yes"), "Require owner confirmation for deletes and full replaces?", "yes")?;
    }
    let memory_backend = if access == "read-only" || preset == "wiki" {
        "markdown".to_string()
    } else {
        q.choose(&usual(&o.memory, "markdown"), "memory backend", "Memory backend: markdown | sqlite", "markdown", &["markdown", "sqlite"])?
    };
    let usual_port = crate::config::ServerConfig::default().port;
    let free = crate::service::free_port(usual_port);
    if free != usual_port && o.port.is_none() {
        q.say(&format!("The usual port {usual_port} is used on this PC."));
    }
    let port = q.until(&o.port, "HTTP port", &free.to_string(), |a| a.parse::<u16>().map_err(|_| format!("port must be a number up to 65535, not {a:?}")))?;
    let utc_offset_hours = crate::pc::utc_offset_hours().unwrap_or(0);
    Ok(InitAnswers { preset, access, rooms, confirm, memory_backend, port, utc_offset_hours, starter })
}

/// The first person for a folder that has none, when it is wanted.
fn init_starter(dir: &Path, o: &InitOptions, q: &mut Questions) -> Result<Option<Starter>, String> {
    let there = starter::in_the_way(dir);
    if !there.is_empty() {
        let why = format!("a first person needs a folder without {}", there.join(", "));
        if o.starter.as_deref().is_some_and(|v| matches!(v.trim().to_lowercase().as_str(), "yes" | "y")) {
            return Err(why);
        }
        q.say(&format!("No first person is put in: {why}."));
        return Ok(None);
    }
    let known: Vec<&str> = starter::languages().collect();
    let default = crate::summary::text::language(crate::pc::language().as_deref());
    let s = q.until(&o.lang, &format!("Language of the first person: {}", known.join(" | ")), default, |a| Starter::new(&a))?;
    let want = q.yes(&o.starter, &format!("Put in {}, a librarian cat who shows you around, with a first room and its rules?", s.name()), "yes")?;
    Ok(want.then_some(s))
}

/// The world, the user and the personal details. A conversation can settle all
/// of it where the tools may write, so here it is only asked for when the user
/// wants that. With an option for any of it nothing is asked: what the options
/// do not say stays open.
fn init_rest(s: &mut Starter, o: &InitOptions, q: &mut Questions) -> Result<(), String> {
    let given = o.personal.is_some() || o.private.is_some() || world_options(o);
    let ask = !given
        && (!s.writes || {
            q.say(&s.later());
            q.choose(&None, "answer", "later | now", "later", &["later", "now"])? == "now"
        });
    s.world = init_world(s, o, q, ask)?;
    let personal = if ask { None } else { o.personal.clone().or_else(|| Some("unknown".into())) };
    s.personal = init_personal(s, &personal, q)?;
    let personal = o.personal.is_some() || (ask && !q.ended);
    if !s.remembers && o.private.as_deref().is_some_and(|v| v.trim().to_lowercase().starts_with('y')) {
        return Err("--private yes needs access memory or full: nothing can be written down here".into());
    }
    if s.remembers && (ask || o.private.is_some()) {
        // never when nobody answered
        s.private = q.yes(&o.private, s.private_question(), "yes")? && !(q.ended && o.private.is_none());
    }
    // only what there is an answer to: what was skipped may be asked again
    let some = |texts: [&String; 2]| texts.iter().any(|t| !t.trim().is_empty());
    s.settled = [
        o.world.is_some() || some([&s.world.kind, &s.world.name]),
        o.user.is_some() || o.call.is_some() || some([&s.world.user, &s.world.call]),
        personal,
        o.private.is_some() || (ask && !q.ended),
    ];
    Ok(())
}

/// What people do when they are asked something about themselves that is not
/// written down. What nobody can write down would be something else next time,
/// so without memories nothing is made up; nor when nobody answered the question.
fn init_personal(s: &Starter, given: &Option<String>, q: &mut Questions) -> Result<&'static str, String> {
    const WHY: &str = "nothing can be written down here, and a made-up answer would be another one next time";
    let answer = if given.is_none() && !s.remembers {
        q.say(&format!("People will say that they do not know personal details that are not written down: {WHY}."));
        "unknown".to_string()
    } else {
        if given.is_none() {
            q.say(s.question());
        }
        let a = q.choose(given, "answer", "personal", "invent", &starter::PERSONAL)?;
        if q.ended && given.is_none() { "unknown".to_string() } else { a }
    };
    if answer == "invent" && !s.remembers {
        return Err(format!("invent needs access memory or full: {WHY}"));
    }
    Ok(starter::PERSONAL.into_iter().find(|p| *p == answer).unwrap_or("unknown"))
}

fn world_options(o: &InitOptions) -> bool {
    [&o.world, &o.world_name, &o.world_facts, &o.user, &o.call].iter().any(|v| v.is_some())
}

/// The world the people live in and who the user is in it: one of the list,
/// where Enter takes what the list has, or the user's own. Every question may
/// be left empty, and what nobody could write down is not asked for.
/// Without `ask`, what no option says is taken from the list.
fn init_world(s: &Starter, o: &InitOptions, q: &mut Questions, ask: bool) -> Result<starter::World, String> {
    let given = [&o.world, &o.world_name, &o.world_facts, &o.user, &o.call].into_iter().flatten().any(|v| !v.trim().is_empty());
    if !s.remembers {
        if given {
            return Err("--world, --world-name, --world-facts, --user and --call need access memory or full: nothing can be written down here".into());
        }
        return Ok(starter::World::default());
    }
    let (samples, text) = (s.worlds()?, s.world_questions());
    if ask {
        q.say(text.kind);
        for (i, w) in samples.iter().enumerate() {
            q.say(&format!("  {}. {}: {} ({})", i + 1, w.kind, w.line, w.name));
        }
    }
    let kind = o.world.clone().or_else(|| (!ask).then(String::new));
    let mut w = q.until(&kind, "world", "", |a| match a.parse::<usize>() {
        Ok(n) if (1..=samples.len()).contains(&n) => Ok(samples[n - 1].world()),
        Ok(n) => Err(format!("there is no world {n}: choose 1 to {}, or write your own", samples.len())),
        Err(_) => Ok(samples.iter().find(|w| w.id == a).map(starter::Sample::world).unwrap_or(starter::World { kind: a, ..Default::default() })),
    })?;
    let known = !w.kind.is_empty();
    let mut next = |option: &Option<String>, question: &str, proposed: &str, open: bool| {
        if option.is_none() && !(ask && open) { proposed.to_string() } else { q.ask(option, question, proposed) }
    };
    // without a world there is nothing to name, unless an option does
    let name = next(&o.world_name, text.name, &w.name, known);
    if name != w.name {
        w.line.clear();
        w.name = name;
    }
    let facts = next(&o.world_facts, text.facts, &w.facts.join(starter::FACTS), known);
    w.facts = facts.split(starter::FACTS).map(|f| f.trim().to_string()).filter(|f| !f.is_empty()).collect();
    w.user = next(&o.user, text.user, &w.user, true);
    w.call = next(&o.call, text.call, &w.call, true);
    Ok(w)
}

/// Keep the answers about the world as memories, through the same call as every
/// other memory. The workspace is there by now, so a failure is only told.
fn remember_world(dir: &Path, s: &Starter) -> Vec<String> {
    let facts = s.memories();
    if facts.is_empty() {
        return Vec::new();
    }
    let ws = match Workspace::open(dir, None) {
        Ok(ws) => ws,
        Err(e) => return vec![format!("not written down, what you said about the world: {e}")],
    };
    let add = |(owner, text): &(&str, String)| tools::memory_add(&ws, tools::NewMemory { owner, text, source: "init", ..Default::default() });
    let failed: Vec<String> = facts.iter().filter_map(|f| add(f).err().map(|e| format!("not written down for {}: {e}", f.0))).collect();
    let kept = facts.len() - failed.len();
    let mut said = failed;
    if kept > 0 {
        said.insert(0, format!("wrote down what you said about the world ({kept} memories)"));
    }
    said
}

/// Write the files of `init`; returns what to say about them.
fn init_write(dir: &Path, a: &InitAnswers, config: &str, utc_offset_hours: i32, new: &mut starter::New) -> Result<Vec<String>, String> {
    let mut said = Vec::new();
    if let Some(s) = &a.starter {
        let files = s.files(&crate::util::today(utc_offset_hours));
        for (rel, data) in &files {
            new.file(dir, rel, data)?;
        }
        said.push(format!("wrote {}, the first room and the rules ({} files in people, rooms, rules and templates)", s.name(), files.len()));
    }
    let setup = dir.join(crate::setup::SETUP_FILE);
    if setup.exists() {
        said.push(format!("kept {}", setup.display()));
    } else {
        let rooms: Vec<String> = a.rooms.iter().map(|(r, _)| r.clone()).collect();
        new.file(dir, crate::setup::SETUP_FILE, render_setup(&rooms, a.port).as_bytes())?;
        said.push(format!("wrote {}", setup.display()));
    }
    if ensure_gitignore(dir)? {
        said.push("added .seogo/local/ to .gitignore (per-PC state: locks, journals, audit log)".into());
    }
    new.file(dir, "seogo.toml", config.as_bytes())?;
    said.push(format!("wrote {}", dir.join("seogo.toml").display()));
    Ok(said)
}

/// Make sure `.gitignore` ignores the per-PC state folder. Returns true when it was added.
pub fn ensure_gitignore(dir: &Path) -> Result<bool, String> {
    let p = dir.join(".gitignore");
    let failed = |e: std::io::Error| format!("{}: {e}", p.display());
    let old = match std::fs::read(&p) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(failed(e)),
    };
    if old.starts_with(b"\xff\xfe") || old.starts_with(b"\xfe\xff") {
        return Err(format!("{}: this file is UTF-16, which git does not read; save it as UTF-8 and try again", p.display()));
    }
    // in whatever encoding: what is there stays byte for byte
    let text = String::from_utf8_lossy(&old);
    if text.lines().any(|l| matches!(l.trim(), ".seogo/local/" | "/.seogo/local/" | ".seogo/local" | "/.seogo/local" | ".seogo/" | "/.seogo/")) {
        return Ok(false);
    }
    let start = if old.is_empty() || old.ends_with(b"\n") { "" } else { "\n" };
    let mut f = std::fs::OpenOptions::new().append(true).create(true).open(&p).map_err(failed)?;
    std::io::Write::write_all(&mut f, format!("{start}# seogo per-PC state (locks, journals, audit log, approvals)\n/.seogo/local/\n").as_bytes())
        .map_err(failed)?;
    Ok(true)
}

pub fn init_interactive(dir: &Path, options: &InitOptions) -> Result<(), String> {
    let stdin = std::io::stdin();
    let mut lock = stdin.lock();
    let mut out = std::io::stdout();
    init_options(dir, options, &mut lock, &mut out).map(|_| ())
}

/// The process ends: wait for the last lines of the call log.
fn settle(log: &Option<Arc<crate::calllog::CallLog>>) {
    if let Some(l) = log {
        l.settle();
    }
}

/// Call one tool through the real MCP protocol in this process (`seogo call`
/// without a server). Returns (is_error, text).
pub fn call_tool(ws: Workspace, name: &str, args: Value) -> Result<(bool, String), String> {
    // what a killed server left comes first. The call itself has only a part of its limit for that
    if Seogo::writes(name) == Some(true)
        && args["dry_run"] != true
        && !args.as_object().is_some_and(|a| only_shows(name, a))
        && let Err(e) = crate::accept::settled(&ws, crate::txn::command_wait())
    {
        return Ok((true, error_json(&crate::accept::not_started(&e))));
    }
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().map_err(|e| e.to_string())?;
    let log = crate::calllog::CallLog::open_default().map(Arc::new);
    let mut seogo = Seogo::new(Arc::new(ws)).with_log(log.clone());
    (seogo.via, seogo.client) = ("call", Some("cli"));
    let r = rt.block_on(call_in_process(seogo, name, args));
    settle(&log);
    r
}

async fn call_in_process(seogo: Seogo, name: &str, args: Value) -> Result<(bool, String), String> {
    use rmcp::ServiceExt;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let (client, server) = tokio::io::duplex(1 << 20);
    let (sr, sw) = tokio::io::split(server);
    // serve() waits for the handshake, so it runs alongside the client side
    let server_task = tokio::spawn(async move {
        if let Ok(svc) = seogo.serve((sr, sw)).await {
            let _ = svc.waiting().await;
        }
    });
    let (cr, mut cw) = tokio::io::split(client);
    let mut lines = tokio::io::BufReader::new(cr).lines();
    let send = |v: Value| format!("{v}\n");
    cw.write_all(
            send(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "seogo-call", "version": crate::util::version()}}}))
                .as_bytes(),
        )
        .await
        .map_err(|e| e.to_string())?;
    // wait for the initialize answer
    loop {
        let l = lines.next_line().await.map_err(|e| e.to_string())?.ok_or("server closed")?;
        if serde_json::from_str::<Value>(&l).ok().is_some_and(|v| v["id"] == 1) {
            break;
        }
    }
    cw.write_all(send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).as_bytes()).await.map_err(|e| e.to_string())?;
    cw.write_all(send(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": name, "arguments": args}})).as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    let res = loop {
        let l = lines.next_line().await.map_err(|e| e.to_string())?.ok_or("server closed")?;
        if let Ok(v) = serde_json::from_str::<Value>(&l)
            && v["id"] == 2
        {
            break v;
        }
    };
    drop(cw);
    server_task.abort();
    if let Some(e) = res.get("error") {
        let msg = e["message"].as_str().unwrap_or("").to_string();
        return Ok((true, if msg.trim_start().starts_with('{') { msg } else { error_json(&msg) }));
    }
    let r = &res["result"];
    let text: String = r["content"].as_array().into_iter().flatten().filter_map(|c| c["text"].as_str()).collect();
    Ok((r["isError"] == true, text))
}

/// Resolves on Ctrl+C, and on SIGTERM (Unix) or a console close, logoff or
/// shutdown (Windows), so the server can write what it holds before exit.
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate()).ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = async { match term.as_mut() { Some(t) => { t.recv().await; } None => std::future::pending().await } } => {}
        }
    }
    #[cfg(windows)]
    {
        use tokio::signal::windows::{ctrl_close, ctrl_logoff, ctrl_shutdown};
        let (mut close, mut logoff, mut shutdown) = (ctrl_close().ok(), ctrl_logoff().ok(), ctrl_shutdown().ok());
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = async { match close.as_mut() { Some(s) => { s.recv().await; } None => std::future::pending().await } } => {}
            _ = async { match logoff.as_mut() { Some(s) => { s.recv().await; } None => std::future::pending().await } } => {}
            _ = async { match shutdown.as_mut() { Some(s) => { s.recv().await; } None => std::future::pending().await } } => {}
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
