//! What the tools take: one shape for each, as the clients see it in the list of tools.

use rmcp::schemars;
use serde::Deserialize;
use serde_json::{Map, Value};

// Conventions (every tool): the target is `id`, several targets are `ids`, a
// body is `text`; lists take `limit` and `offset`; large answers take
// `max_bytes` and say `truncated` with a `next` hint; writes take `dry_run`,
// `diff`, `confirm`, `room`, `room_token`, `actor` and `request_id`. Unknown arguments are
// refused.

thread_local! {
    /// The identity a read tool runs under: set by `call_tool` from the
    /// connection binding for the duration of one call on its worker thread.
    pub(super) static READ_WHO: std::cell::RefCell<Option<Who>> = const { std::cell::RefCell::new(None) };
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
            pub(super) fn who(&self) -> Who {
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
    /// about, daily, where, check, interview, world, connect, panel (the people beside the chat), person, newface (pictures for somebody new or here already: "make me somebody new", "pictures for Ben"), room, members, rules, memory, private, personal, photos (pictures of people, in a chat without commands or pictures; else newface), faces (above answers), keeper, care, nightly, pack (packs and backups) or other-pc (work on another computer of the user, show how something looks there, send one of the people here there, or a copy of this folder there); none: what is there and what to do next.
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
    /// when they changed) and ids of people. Not after a summary. [] = nothing: send all of it.
    #[serde(default)]
    pub have: Option<Vec<String>>,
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
        /// "memory": change only the memories on this computer, by a change of the name that came from another computer.
        #[serde(default)]
        pub scope: Option<String>,
        /// The user says that every other computer has synced (or has a seogo that moves files outside git): go on where the answer asked for that.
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
        /// An SVG of a person becomes a webp and lies beside it; with dry_run `look_at` names the picture, to be looked at first.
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
        /// How the picture was made: "drawn", "generated" (by a program for pictures) or "photo".
        #[serde(default)]
        pub made: Option<String>,
        /// The square that shows the face, [x, y, side] in thousandths of the picture, e.g. [200, 105, 605]: for the small picture in chats.
        #[serde(default)]
        pub face: Vec<u32>,
        /// Up to 20 pictures to keep at once, instead of source; id, fields and made count for those without their own.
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
    #[serde(default)]
    pub made: Option<String>,
    #[serde(default)]
    pub face: Vec<u32>,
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
        /// "drawn", "generated" or "photo"; "" takes it away.
        #[serde(default)]
        pub made: Option<String>,
        /// The square that shows the face, as in resource_register; [] takes it away.
        #[serde(default)]
        pub face: Option<Vec<u32>>,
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
