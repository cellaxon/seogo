# Configuration reference

seogo reads three configuration files:

| file | where | committed | holds |
|---|---|---|---|
| `seogo.toml` | workspace root (or `--config <file>`) | yes | what the files mean: node types, relations, bundles, memory, writes, permissions |
| `.seogo/setup.toml` | workspace | yes | how a computer is set up: version, port, rooms, clients, schedule, storage rules |
| local config | per user, outside the workspace | no | per-computer commands (hooks) and the mirror folder |

All three are TOML. What `seogo setup --connect` chose is a fourth file, which seogo writes itself ([connections](#connections)). **Unknown keys are errors** in every table (`deny_unknown_fields`), so a
typo fails the load instead of being ignored. When a file does not load, the error first says
whether the workspace needs a newer seogo (`min_seogo` in `.seogo/setup.toml`). Paths inside the workspace are
workspace-relative and use `/`.

Examples: [`examples/`](../examples/). Design background: [DESIGN.md](DESIGN.md).

Contents: [seogo.toml](#seogotoml) · [.seogo/setup.toml](#seogosetuptoml) ·
[local config](#local-config) · [connections](#connections) · [.seogo/client.toml](#seogoclienttoml) ·
[environment variables](#environment-variables)

---

## seogo.toml

```toml
schema_version = 1

[settings]
# ...
[[types]]
# ...
```

### Top level

| key | type | default | meaning |
|---|---|---|---|
| `schema_version` | integer | none | Format version. Put `schema_version = 1` at the top. A missing value loads but `seogo check` warns; `0` is an error; a value newer than this build knows (currently `1`) is refused with "upgrade seogo". |
| `settings` | table | see below | General settings. |
| `types` | array of tables | `[]` | Node types and the sources they are read from. |
| `relations` | array of tables | `[]` | Edges between nodes. |
| `bundles` | array of tables | `[]` | Context bundles (`context_bundle`, `seogo bundle`). |
| `memory` | table | none | Memory store. Without it there are no memory tools. |
| `persona` | table | see below | Which nodes are personas, and what agents are told about them. |
| `maps` | table of tables | `{}` | Lookup tables for templates: `[maps.team]` with `"01" = "Build"` is used as `{map.team[team]}`. |
| `permissions` | table | see below | Roles, room grants, confirmation gates. |
| `write` | table | see below | Write tools (off by default). |
| `resources` | table | none | Registered files (avatars, photos, attachments). |
| `wiki` | table | none | Wiki layer. |
| `server` | table | see below | HTTP server port and token file. |
| `commit` | table | see below | `seogo commit` and its optional daily schedule. |
| `hooks` | table | empty | **Ignored** here (a pulled change must never add commands that a computer runs); `check` warns. Put hooks in the [local config](#local-config). |

Validation on load: type names are unique and every type has at least one source; relation
ends and bundle targets name a known type (or the memory, resource or wiki node type);
`memory.backend`, `memory.update_mode` and `memory.owner_types` are checked;
`commit.schedule.at` must be `HH:MM`.

### `[settings]`

| key | type | default | meaning |
|---|---|---|---|
| `utc_offset_hours` | integer | `0` | Hours from UTC, for "today" (e.g. `no_future` event checks) and the times in the wiki log. `seogo init` writes 0, which is UTC: in Korea set 9. |
| `exclude` | array of strings | `[".git", "target", "node_modules"]` | Directory names never walked. Setting it replaces the default list. |
| `secret_patterns` | array of regexes | `[]` | Extra regexes for text that must never be stored in memory entries or wiki pages (e.g. the word for "password" in your language). Built-in patterns cover common keys and tokens. |
| `secret_builtin` | bool | `true` | Use the built-in patterns: GitHub, GitLab, `sk-`, Slack, Google and AWS keys, private keys, JWTs, bearer tokens, `password: <6+ characters>` and card numbers that pass the Luhn check. The error names the pattern and the character where it matched. Set `false` only if they refuse text you need to store; `secret_patterns` still apply. |
| `protected_paths` | array of strings | `[]` | Paths no store (e.g. a memory store, a migration target) may live in, such as folders owned by other tools. |
| `snippet_chars` | integer | `240` | Maximum characters of a search snippet. |
| `instructions` | string | `""` | Text added to the server instructions shown to MCP clients: after seogo's own text, or, in a workspace with [personas](#persona), between the rule about them and seogo's own text. |

Some clients cut the instructions: Claude Code after 4,096 characters, before its version 2.1.296 after 2,048. `seogo check`
and `seogo doctor` warn when all of them together are longer than 2,048.

### `[[types]]`

| key | type | default | meaning |
|---|---|---|---|
| `name` | string | required | Type name, unique. |
| `description` | string | `""` | Shown by `workspace_types`. |
| `sources` | array of tables | required, not empty | Where nodes come from (below). Several sources merge into one node by id. |
| `label` | string | `"{id}"` | Label template, e.g. `"{tag}"`. |
| `aliases` | array of strings | `[]` | Fields whose values can be used to look a node up. |
| `alias_split` | regex | none | Splits alias values into extra alias parts (e.g. `'[\[\]/]'`). |
| `derive` | array of tables | `[]` | Derived fields (below). |
| `checks` | array of tables | `[]` | Validation rules run by `seogo check` (below). |
| `require_all_sources` | bool | `false` | Every node must come from every source (e.g. each roster record has a folder and vice versa). |
| `default_docs` | array of strings | `[]` | Docs returned by `node_get` when the caller does not name any. |

Fields available on every node: `id`, and the system fields `_path`, `_name`, `_stem` (where
the node came from).

#### `[[types.sources]]`

Every source has `kind`, one of `files`, `dirs`, `records`, `inline`, `sections`, `events`.
Patterns (`pattern`) are a glob string or a list of globs, relative to the workspace.

`seogo check` (also `workspace_check`) warns when a source gives no node, and says where it
looked: the folder does not exist, or nothing in it fits. It is never an error. To leave a type
empty on purpose, keep its folder or file there and empty; a `.gitkeep` or a README in the
folder does not count. While no type and no wiki page was read at all, empty places are named too.

**`kind = "files"`**: one node per matching file. Markdown frontmatter, TOML, YAML and JSON
documents become fields; the file text becomes one doc.

| key | type | default | meaning |
|---|---|---|---|
| `pattern` | glob or list | required | Files to read. |
| `id` | table | `{ from = "name" }` | Id rule (below). |
| `doc` | string | `"body"` | Name of the doc holding the file text. |
| `extract` | array of tables | `[]` | Regex fields (below). |

**`kind = "dirs"`**: one node per matching folder; listed files become docs.

| key | type | default | meaning |
|---|---|---|---|
| `pattern` | glob or list | required | Folders to read. |
| `id` | table | `{ from = "name" }` | Id rule. |
| `docs` | array of strings | `[]` | File names inside the folder that become docs (`PROFILE.md`, ...). |
| `detail` | array of globs | `[]` | Extra docs, relative to the folder (e.g. `"memory/*.md"`). |
| `extract` | array of tables | `[]` | Regex fields; `doc` names the doc to read. |

Two files or folders of one `files` or `dirs` source that give the same id become one node: where they differ, only the first is seen. `workspace_check`
(`warnings`, `duplicate_ids`), `seogo doctor` and the node itself name both places, for at most five ids of a source. Give the source an `id`
that tells them apart, e.g. `{ from = "path" }`, or rename one. Several sources with the same id are one node on purpose.

**`kind = "records"`**: one node per record in a JSONL, JSON, TOML or YAML file.

| key | type | default | meaning |
|---|---|---|---|
| `path` | string | required | The file. |
| `key` | string | required | Field holding the id, or a template such as `"{scope}:{season}"`. |
| `pointer` | string | none | JSON pointer to the array of records (not used for JSONL). |
| `where` | filter | none | Only records matching the [filter](#filters). |

**`kind = "inline"`**: records written in the config itself (e.g. a virtual "home" room).

| key | type | default | meaning |
|---|---|---|---|
| `key` | string | `"id"` | Field holding the id. |
| `records` | array of tables | required | The records. |

**`kind = "sections"`**: one node per heading section of a Markdown file (rule documents). The id is the heading text, or the anchor when the heading ends in `{#anchor}` (a stable id that survives renaming; the title stays in the `heading` field and the anchor is stripped from the text). Ids must be unique within the file: when two sections have the same id, the first keeps it and each later one becomes `<id>@<line>` (its heading line), with a warning in `workspace_check` (`warnings`, `duplicate_ids`), in `seogo doctor` and on the nodes when they are read. No section is merged into another.
The node id and `heading` field are the heading text; `level` is the heading level.

| key | type | default | meaning |
|---|---|---|---|
| `path` | string | required | The Markdown file. |
| `levels` | array of integers | `[2]` | Heading levels that start a section. |
| `not_in_bundles` | array of strings | `[]` | Sections with an anchor that no bundle shows on purpose, by id (see below). seogo 0.3.1 and earlier refuse it: add it when every computer is upgraded. |

When bundles show sections of the type (`rules`, `rules_on_demand` of a bundle with `wrap`), `seogo check` and
`seogo doctor` warn about each section with an anchor (`{#id}`) in its files that no bundle has there: a room prepared with
seogo does not get it (`unlisted_rules` in the JSON). It is never an error. A section inside a shown one is shown with it, and
the sections seogo writes into `AGENTS.md` are not named. One bundle is enough: whether a certain room gets a rule is in
`seogo bundle <name> <room> --size`.
Add the section to a bundle, or name it in `not_in_bundles`. A name there that fits no section, or one that a bundle
shows, is a warning too.

**`kind = "events"`**: an append-only JSONL event log, replayed in (effective date, recorded
time, event id, line) order so that lines merged from several computers give the same result
everywhere. Write tools only ever append to it.

| key | type | default | meaning |
|---|---|---|---|
| `path` | string | required | The JSONL file. |
| `key` | string | required | Field holding the node id. |
| `op` | string | `"op"` | Field holding the operation name. |
| `order` | string | none | Field holding the effective date (`YYYY-MM-DD`); every event must have a valid date. |
| `no_future` | bool | `false` | Reject events dated after today (see `settings.utc_offset_hours`). |
| `create` | array of strings | `[]` | Ops that create a node (an active node created again is an error). |
| `update` | array of strings | `[]` | Ops that change fields. |
| `end` | array of strings | `[]` | Ops that end a node (status becomes `ended_value`). |
| `reopen` | array of strings | `[]` | Ops that make an ended node active again. |
| `suspend` | array of strings | `[]` | Ops that put an active node to sleep (status becomes `dormant_value`). |
| `resume` | array of strings | `[]` | Ops that wake a dormant node. |
| `skip` | array of strings | `[]` | Ops that do not touch nodes (only checked to be JSON objects). |
| `status_field` | string | `"status"` | Field holding the status. |
| `active_value` | string | `"active"` | Status of a live node. |
| `ended_value` | string | `"ended"` | Status after an `end` op. |
| `dormant_value` | string | `"dormant"` | Status after a `suspend` op. |
| `clear_value` | string | none | A field set to this value is removed, together with its `<field>_*` fields. |
| `exclude_fields` | array of strings | `[]` | Event fields not copied onto the node (e.g. `reason`). |
| `event_id` | string | none | Field holding a unique event id. When set, seogo writes a ULID into each new event; the same event id twice is an error. |
| `recorded` | string | none | Field holding the time seogo recorded the event (RFC 3339, UTC). |
| `write` | table | none | How write tools append events (below). Without it the type cannot be written. |

The `op`, `key`, `order`, `event_id` and `recorded` fields never become node fields.

**`[types.sources.write]`** (events only):

| key | type | default | meaning |
|---|---|---|---|
| `create`, `update`, `end`, `reopen` | string | required | Op names written by `node_create`, `node_update` (also with `replace=true`), `node_end`, `node_restore`. |
| `suspend`, `resume` | string | none | Op names written by `node_suspend` / `node_resume`. |
| `id_width` | integer | none | New ids are zero-padded numbers (largest existing + 1). Without it new ids are ULIDs. |
| `folder_field` | string | none | Field that stores the new node's folder name. |
| `folder` | string | none | Folder name template, e.g. `"{id}-{slug}"` (`{id}`, `{slug}` and written fields). |
| `folder_root` | string | none | Parent folder of new folders, e.g. `"people"`. |
| `required` | array of strings | `[]` | Fields that `node_create` must receive. |
| `fields` | table of field specs | `{}` | Field schema. When present, only these fields (and `reason`) are accepted. |

Each entry of `fields` (`[types.sources.write.fields] team = { values = ["01", "02"] }`):

| key | type | default | meaning |
|---|---|---|---|
| `type` | string | `"string"` | `string`, `bool`, `integer` or `date` (`YYYY-MM-DD`). |
| `list` | bool | `false` | The value is a list, e.g. `rooms = ["01", "02"]`. The other keys hold for each item. |
| `values` | array of strings | `[]` | Allowed values (compared as written). |
| `pattern` | regex | none | A string value must match. |
| `max_len` | integer | `500` | Maximum length in characters. |

Written values are always one line, without control characters or `|`. A list has at most 200 different items, and a write
gives all of them: it replaces the list that was there, and `[]` empties it. A relation of the kind `field` follows each
item, and a filter with `eq` or `in` matches when one item does. A list cannot be part of `folder`.

- The answer of `node_update` and `node_restore`, and of their dry run, says under `lists` what is `added` and `removed` and what was there `before`,
  also when `null` takes the whole list away.
  `workspace_types` names the list fields of a type under `lists`.
- Two computers that both change the same list before a sync: the list of the later line in the log counts, and what the other computer
  added is gone without a conflict. Look at the list after the sync and write it again.
- `clear_value` does not work for a list. `[]` empties it, but the field stays, so `exists = true` still matches.
- `same_field` relations, the checks `unique` and `count_per_group`, `{map.name[field]}`, labels and templates take a list as
  one text (`["01","02"]`), not item by item.

#### Id rule (`id = { ... }`)

| key | type | default | meaning |
|---|---|---|---|
| `from` | string | `"name"` | `name` (file or folder name), `stem` (file name without extension) or `path` (workspace-relative path). |
| `pattern` | regex | none | Capture group 1 (or the whole match) becomes the id; items that do not match are skipped. |

#### `extract` entries

| key | type | default | meaning |
|---|---|---|---|
| `field` | string | required | Field to set. |
| `doc` | string | none | Doc to read (`dirs` sources); `files` sources read their own text. |
| `pattern` | regex | required | Multi-line regex; group 1 is the value. |
| `all` | bool | `false` | Collect every match into an array. |

#### `[[types.derive]]`

| key | type | meaning |
|---|---|---|
| `field` | string | Field to set. |
| `from` | string | Source field. |
| `pattern` | regex | Applied to the source field. |
| `replace` | string | Replacement with `$1`-style groups. |

All four are required.

#### `[[types.checks]]`

Every check has `kind`, an optional `where` [filter](#filters) selecting the nodes it applies to
(except `count_per_group`, see below), and `warn` (bool, default `false`: report a warning
instead of an error).

| kind | keys | meaning |
|---|---|---|
| `pattern` | `field`, `pattern` (regex, default `""`), `template` | The field must match the regex. `template` is rendered against the node first (e.g. `'\[{map.team[team]}/'`) and used instead of `pattern`. |
| `unique` | `field` | Values are unique among the selected nodes. |
| `count_per_group` | `group`, `scope` (filter), `where` (filter), `count` (required) | For each distinct `group` value among nodes matching `scope`, exactly `count` of them also match `where` (e.g. one lead per team). |
| `equal_fields` | `fields` (array) | All listed fields are equal. |
| `require_files` | `files` (array) | Files (relative to the node folder `_path`) must exist. |
| `doc_size` | `doc`, `max_lines`, `max_bytes` | The doc must not grow beyond the given size. |

### `[[relations]]`

Every relation has `kind`, `name`, `from` and `to` (type names). Follow a relation with
`"name"` (outgoing) or `"<-name"` (incoming).

| kind | extra keys | meaning |
|---|---|---|
| `field` | `field` (required), `target_field` (default `"id"`), `from_where`, `to_where` | `from.field` value(s) point at the `to` node whose `target_field` equals them. |
| `same_field` | `field` (required), `from_where`, `to_where` | Nodes sharing the same `field` value. |
| `table` | see below | Rows of Markdown tables in a doc of the `from` node. |
| `links` | `doc` (default: every doc) | Markdown links `[text](relative/path)` from docs of the `from` node to the `to` node with that path. |
| `parent` | none | The nearest ancestor folder that is a `to` node. |
| `cross` | `from_where`, `to_where` | Every selected `from` node to every selected `to` node. |

`from_where` and `to_where` are [filters](#filters).

`kind = "table"`:

| key | type | default | meaning |
|---|---|---|---|
| `doc` | string | `"body"` | Doc holding the table. |
| `pattern` | regex | required | Applied to the reference cell; group 1 is the reference value. |
| `cell` | integer | `0` | Cell (0-based) holding the reference. |
| `target_field` | string | `"id"` | Field of the `to` node the value is compared with. |
| `skip_rows` | array of strings | `["\|---", "\| ---"]` | Lines starting with any of these are not data rows (e.g. the header row). |
| `strict` | bool | `false` | Every data row must resolve, be unique, have `cells` cells and a non-empty last cell, and pass `verify`. |
| `cells` | integer | none | Expected cell count in strict mode. |
| `verify` | array of `{ cell, any_of }` | `[]` | Strict mode: cell `cell` must equal one of the `any_of` templates rendered against the target node. |
| `from_where`, `to_where` | filter | none | Restrict both ends. |

### `[[bundles]]`

A bundle renders one Markdown text for a target node (e.g. a room): its doc, its members'
docs and memories.

| key | type | default | meaning |
|---|---|---|---|
| `name` | string | required | Bundle name. |
| `description` | string | `""` | Shown to clients. |
| `target` | string | required | Type of the target node. |
| `wrap` | string | none | Another bundle rendered after this bundle's `rules`. Only a bundle with `wrap` renders `rules`. |
| `layout` | string | `"card"` | `card`: with [personas](#persona) as members the text starts with a [card](#the-card-of-a-room), then the target's doc, the rules, the members and `pick_docs`. `plain`: rules, target, members, without a card. Without personas it is always `plain`. The bundle that is asked for decides, not the ones it wraps. |
| `warn_bytes` | integer | none | `seogo check`, `workspace_check` and `seogo doctor` warn about each target whose text is larger than this many bytes ([sizes](#bundle-sizes)). It is never an error and never shortens the text. Without it there is no warning. |
| `warn_member_bytes` | integer | none | The same for one member: `check` and `doctor` count the members whose docs and memories are larger, and name the three largest. 4000 is a good start for personas. |
| `cases` | array of tables | required | The first case whose `when` matches the target is used. |

`[[bundles.cases]]`:

| key | type | default | meaning |
|---|---|---|---|
| `when` | filter | none (matches all) | Filter on the target node. |
| `members` | array of strings | `[]` | Relations followed from the target (`"in_room"` outgoing, `"<-in_room"` incoming). |
| `members_all` | string | none | Every node of this type is a candidate member. |
| `members_ids` | array of strings | `[]` | Fixed member ids (with `members_type`). |
| `members_type` | string | none | Member type for `members_ids`. |
| `self_member` | bool | `false` | The target itself is a member. |
| `member_where` | filter | none | Filter applied to members. |
| `pick` | bool | `false` | Members must be named by the caller (`ids`; `--people` on the command line); otherwise only the target doc and `pick_docs` are returned. |
| `pick_docs` | array of strings | `[]` | Workspace files shown in pick mode while nobody is named (e.g. a generated index); with a card `include` gets one at any time. |
| `rules` | array of strings | `[]` | Rule nodes (heading text or id) rendered before the wrapped bundle (see `wrap`). |
| `rules_on_demand` | array of strings or tables | `[]` | Rule nodes that are only named after `rules`, each with one line and the call that reads it ([read when needed](#read-when-needed)). |
| `rules_from` | string | none | Field of the target that names more rules, shown after `rules` ([what a room says itself](#what-a-room-says-itself)). |
| `rule_type` | string | `"rule"` | Node type of `rules`, `rules_on_demand` and the names in `rules_from`. |
| `target_doc` | string | `"body"` | Doc of the target shown first. |
| `docs` | array of strings | `[]` | Member docs, in order. |
| `docs_on_demand` | array of strings or tables | `[]` | Member docs that are only named in each member's part, the same way. `include` loads them in full. |
| `optional_docs` | array of strings | `[]` | Docs the caller may add with `include`. The text does not mention them. |
| `intro` | string | `""` | Text before the members. |
| `item_heading` | string | `"# {id}"` | Heading template per member. |
| `doc_heading` | string | `"## {doc}"` | Heading template per doc. |
| `footer` | string | `""` | Text at the end. |
| `summary` | bool | `false` | Add a member table (label, id, docs, details). |
| `require_docs` | bool | `false` | Fail if the first of `docs` is missing or blank for a member. Another one that is missing is named in the text and in `seogo check` (up to 0.4.0 it failed too). |
| `min_members` | integer | `0` | Fail with fewer members. |
| `count_pattern` | string | none | Text that must appear in the target doc; `{n}` is the member count (e.g. `"Members: {n}"`). |
| `consistent_with` | array of strings | `[]` | The member set must equal the set reached through these relations; otherwise the bundle fails ("regenerate needed"). |
| `memories` | bool | `false` | Append each member's active memories. |
| `recent_memories` | integer | none | Only the latest N of them ([which memories](#which-memories)). Needs `memories_always`. The argument of the same name wins. |
| `memories_always` | array of strings | none | Memories with one of these tags are always shown and do not count for `recent_memories`. |
| `memories_on_demand` | array of strings | `[]` | Memories with one of these tags are only counted. |
| `people` | string | `"basic"` | With a card and nobody named: `basic` gives a line about each member ([basics](#the-card-of-a-room)), `full` the texts of all of them. |
| `max_basics` | integer | `12` | With more members than this only those of `lead_where` get a line. |
| `lead_where` | filter | none | The members who lead the room, e.g. `{ field = "lead", eq = true }`. They speak when a message calls nobody. |
| `lead_from` | string | none | Field of the target that names who leads it, in this order. It wins over `lead_where` ([what a room says itself](#what-a-room-says-itself)). |
| `keeper` | bool | `false` | The card says who [keeps the workspace](#the-keeper). |
| `pick_random` | integer | none | When a message calls nobody, this many members at random speak instead (1 to 20). |
| `warn_bytes`, `warn_member_bytes` | integer | the bundle's | Replace those of the bundle for the targets of this case. |

#### The card of a room

In a workspace with [personas](#persona) a bundle does not send everybody's texts. It gives what is needed to prepare the room; the
texts of a persona come when that persona is going to speak. The answer starts with a short card:

```text
# Room card: Dev

- Speakers: not chosen yet; 2 people are in this room (node_related(id="01", type="room", relation="<-in_room", related_type="person") lists them)
- Next: before you write as someone, load their texts: context_bundle(name="room", id="01", ids=["<id or name>"]) (several at once in ids; not those whose texts you still see), or for="<the whole message>" instead of ids ...
- This text is room:1f2e3d4c.
- Answer as the speakers. The room's rules win over this. Write each name label exactly in the form this room's document shows (else as under People), bold included.
- If this text ends with a "truncated" note, read every remaining part before you answer.
- Not for texts to other agents, nor for agents given only a coding task.
- Writing is on in this folder: the seogo tools can change it, so never say that you only read here. Whether to ask first is up to the rules and your own instructions.
```

The line about writing says what `[write]`, `[memory]` and the default role allow: everything, memories only, or nothing. It is left out
where that is not certain: when there are `[[permissions.rooms]]`, or the role may write only a part (some groups or `types`).

Then come the target's doc, the rules, the basics of the personas, the texts of the personas named in `ids`, and in pick mode the
files of `pick_docs`. A bundle that shows one persona (`self_member`) prepares no room and has no card. Members who are not
active (for a type with an event log: `active_value`) are not in the basics and do not speak. Their texts come
when `ids` names them, and the card says that they are only for reading.

- **Basics** are one line for each member: label, id and the fields of `[persona] basics`, cut at 300 bytes. Only for choosing who
  speaks. A field can be read from a document:
  `extract = [{ field = "voice", doc = "PROFILE.md", pattern = '^- Voice:\s*(.+)$' }]`. A field that a persona lacks is left out;
  `seogo doctor` says when nobody has any of them.
- **Large rooms** (more than `max_basics` members) show only those of `lead_where`. Without it the card says how many personas there
  are and how to look for one.
- **One member**, or `people = "full"`: the texts come at once, for there is nobody to choose.
- **A list inside the room's document** can be left out: put `<!-- seogo:omit begin -->` on the line before it and
  `<!-- seogo:omit end -->` on the line after it. The card says how much is missing and how to read it. The check of members against
  the list still sees it. Markers without a partner change nothing, and `seogo check` names them.
- **`pick_docs`** come while nobody is named in `ids` or chosen for `for`, a file over 8,000 bytes not even then: the card names it.
  `include=["<file>"]` gets one at any time.
- **`require_docs`** looks at the first of the `docs` of everybody while nobody is named (not in pick mode), else at those of the personas in `ids`.
- `[persona] card` replaces the lines of the card, with `{room}`, `{speakers}` and `{next}`. The heading stays, because agents are
  told to look for it, and so do the lines about whom the card is not for and what was left out.
- `layout = "plain"` gives the text of earlier versions.

#### Who speaks

An agent passes the message it is about to answer: `context_bundle(name="session", id="01", for="<the whole message>")`. Then one call
prepares the room and brings the texts of the persona who answers. The first that fits decides, and the card says why:

1. `ids`: the personas the caller names. `pick=N` adds N members at random.
2. The personas the message calls.
3. Everyone, when the message asks them all and the room allows it (below).
4. `pick=N`, or `pick_random` of the case: members at random who work now.
5. The members whom the room itself names (`lead_from`), else those of `lead_where`.
6. Nobody: the agent chooses from the card and the basics, and calls again with `ids`.

Without `ids`, `for` and `pick` there are only basics.

- **A name is a call only when that is certain.** First come the personas who are spoken to: `@name`, a name with a comma at the start
  of a sentence, a greeting before it, in Korean also a calling ending (a name that ends in "i" may lose it there). When there are none: the one persona whose full name is in
  the message, or whose name has a Korean title. Of several who are only spoken about none is certain. Anything else may be an
  ordinary word ("Will you check this?"), also a piece of a label (`alias_split`: a team, a role) and a nickname; the card then
  says "Perhaps the message means: ...". So it does when several personas have the name. A name that six or more members or all of
  them share is not looked at.
- **A list of names at the start of a sentence** calls everyone in it: "Sora, Ben, Seorangi. What do you think?", "Hi Sora and Ben,". The sentence
  has nothing before the mark but names, with commas, `and` or Korean particles and titles between them. After two names with a comma the last one needs no mark ("Sora, Ben, Seorangi what do you think?"). "What do Sora and Ben think?" is no such list. When a persona of the
  workspace who is not in the room is in the list, the card says so: "Also called, but not in this room: ...".
- **A question to everyone** ("What does everyone think?") is answered by everyone who works in the room, in a room of more than five by three: up to two whose
  texts mention the subject, each for other words of it, and the rest at random. "What do the others think?" leaves out the personas in `have`. This counts only in a room whose
  document (`target_doc`) has the comment `<!-- seogo:everyone -->`; the rooms of a new folder have it at the end of the line "Who answers". `pick_random` and `people = "full"` win over it, and so
  does `pick` of the caller. When the message calls somebody by name ("Sora, what does everyone think?"), that persona answers. It is known by its words, in English or Korean
  (`[everyone]` in `locales/*.toml`). "Delete all of them", "translate everyone's comments" and "do you think everyone will like it?" are no such questions: one persona answers a task. When
  seogo misses one, one persona answers as before; call the others by name then.
- **What is quoted is not looked at**: lines that begin with `>` and code blocks, for names and for a question to everyone, and for the latter also what stands in quotation marks.
- In a **large room** (more than `max_basics` members) where nobody is called, the card also names up to five personas whose texts
  mention what the message is about.
- An answer in parts names the chosen `ids` in its last line. The next part is asked for with those, not with `for` or `pick`.
- **When only the persona changes**, the call on the card brings only that persona: `context_bundle(name="room", id="01", ids=["0002"])`, several at once in `ids`, or `for` and `pick` in place of `ids`. It
  works where one bundle wraps another (`wrap`), as `session` does with `room`: the wrapped one never had the rules, so for an agent that names or looks for a speaker it leaves out the room too, and says so in its
  first line. When `for` calls nobody for certain, the answer is only that, and who may be meant. A persona of another room comes the same way: the rules stay those of the room card in the conversation. seogo does not know
  whether the card is still there, so the line also says what to do when it is gone: prepare the room of the chat. `have=[]` (I have nothing) brings everything, and so do `seogo bundle` and a call without `ids`, `for` and `pick`.
- `have=["room:<code>"]` leaves out what the conversation has already: the room's document, the rules and the basics. The card
  names the code, which is a hash of these texts. When they changed since, or for `have=["room"]` without a code,
  they come again and the card says so. `have=["0002"]` leaves out the texts of that persona; those have no code. A text without the
  room starts with `# Speaker card`, not `# Room card`, so it does not pass for a prepared room. seogo remembers nothing: do not
  use `have` after a summary.
- **A room that is open hears that its rules changed.** When the document, the rules or the short lines about the personas of a room
  are another text than this conversation got, the next answer of any seogo tool says so once: `room_changed`, a field of a JSON answer or a last line of a text. It names
  the call that brings the new text. An answer that failed does not have it; the next one does. So it is also in the conversation that changed the rule itself, and when a
  helper AI uses the connection of the conversation, the helper may be the one that hears it. It does not reach:
  - a conversation that calls no tool;
  - one that was open while the server was restarted. It has to connect again, and then knows nothing of before;
  - a program that uses MCP without sessions (its version 2026-07-28);
  - changes in the persona's own files (`PROFILE.md` and others): the code is not about those.
- **A bundle without a card** (`layout = "plain"`, or members who are not personas) gives everybody's texts, whatever `for` says:
  nothing would tell who is missing. It has no `have` either.
- The message is not written to the call log, only its length.

#### When a long chat is compacted

An agent program makes a long conversation shorter: a summary replaces it, and the rules of the room and the texts of the personas are gone. A room can say what belongs into that summary, in a section of its document (`target_doc`)
with the heading `When this chat is compacted` (in a Korean folder the one that `seogo guide rules --lang ko` names). Two or three lines are enough: what to keep, what to leave out, who goes on afterwards. There is no setting for it. Three examples:

```md
## When this chat is compacted            <- a tea house, where people come and go

- Keep who is here and what we talk about. Here is whoever spoke in the last 10 answers, five at most: leave out first who has been silent longest. Whoever was sent away is not here any more; whoever was asked to stay is.
- Of the others only the name and one line about what was said.
- Afterwards get the texts of all who are here in one call. When a message calls nobody, the one who spoke last answers.
```

```md
## When this chat is compacted            <- a pottery class

- Keep the step we are at, the exercise and the hints that were given, what was understood and what was not, and what comes next. An answer that was not told yet: only that it is open, not the answer.
- Leave out finished exercises word for word.
- Afterwards the teachers of this step go on.
```

```md
## When this chat is compacted            <- a boat yard, where work is done

- Keep decisions and requests in the words they were said in, how far the work is, checks as passed, failed or not run, where the results are, and what must not be done.
- Leave out the output of commands, and what stands in a document already: its name is enough.
- Afterwards get the texts of everybody who was speaking in the matter at hand, not only of the last one.
```

What comes first: what the user writes behind the command for it (`/compact ...`), then this section, then what seogo says by itself. That is: keep the name of the room, who was speaking in the matter at hand, that matter,
decisions and requests, promises and what is left to do; leave out the texts of rules, room and personas and the output of tools; and go on with the same personas. Passwords, tokens and private memories never belong into a summary.

seogo says this in the [instructions of a connected bot](#connections), and for a bot that runs Claude Code also with two hooks (`--compact-hook`). It does not read the summary: an agent writes it, so look at one when you wrote a new section.

On the command line: `seogo bundle session 01 --for "<the whole message>"`, `--pick N`, `--have room:<code>`. These read the files directly,
because an older server would not know them.

#### <a id="what-to-write-in-the-files-of-a-person"></a>What to write in the files of a persona

The texts of a speaker are read before every first answer. Write **what speaking needs into one short file**: voice, character, what
never to say or do. Everything else (background, interests, past work) goes into another file, which an agent opens when an answer
needs it. The card of a speaker says how (`node_get`, `memory_search`).

```toml
[[bundles]]
name = "room"
target = "room"
warn_member_bytes = 4000
[[bundles.cases]]
members = ["<-in_room"]
docs = ["PROFILE.md"]
docs_on_demand = [{ name = "NOTES.md", about = "Background, interests and past work." }]
```

#### Which memories

A number alone can drop the decision that counts, e.g. the one that changed how somebody speaks. So `recent_memories` in a case asks
for `memories_always`, also when it is empty:

```toml
memories = true
recent_memories = 10
memories_always = ["decisions"]      # all of them, however old
memories_on_demand = ["history"]     # none of them
```

A memory with a tag of both lists is shown. The heading says how many are missing and why, and that `memory_search` finds them.

#### Bundle sizes

An agent reads the whole bundle in every new conversation, so its size is a cost that comes back.

```sh
seogo bundle session --size        # every target: size and parts
seogo bundle session 01 --size     # one target: also each rule and doc, and each member
```

Both print JSON and read the files directly, also when a server runs; an agent gets the second one
with `context_bundle(..., mode="size")`. Sizes are in `bytes` (UTF-8, as in `max_bytes` and
`warn_bytes`) and `chars`. The two differ by language: a Korean character has 3 bytes, an English
one 1. The `parts` always add up to the whole text:

| part | what |
|---|---|
| `card` | The [card](#the-card-of-a-room). |
| `people` | The [basics](#the-card-of-a-room) of the personas. |
| `rules` | Rule sections. |
| `target` | The target's own doc. |
| `pick_docs` | Files shown in pick mode. |
| `docs` | Member docs. |
| `memories` | Active memories. |
| `on_demand` | The lines that name rules and docs to read when needed. |
| `layout` | Member headings, the member table, `intro` and `footer`. |

`members` is another cut of the same text: how much of it belongs to each member. For a `pick`
bundle the size is that of the text without chosen members; give `--people` to measure with them.

#### What a room says itself

Rooms that differ only in who answers first and which rules they follow need no case of their own. Two settings name a field of
the target, and each room has its own value there: a list or one name.

```toml
[[bundles.cases]]            # of the bundle "room"
members = ["<-in_room"]
lead_from = "first"

[[bundles.cases]]            # of the bundle "session", which wraps "room"
rules = ["common"]           # every room
rules_from = "rules"         # and what this room asks for
```

```json
{"date": "2026-01-05", "op": "open", "id": "02", "name": "Design", "first": ["0003"], "rules": ["work", "records"]}
```

- `lead_from`: ids or aliases of members, in the case that has the `members`. When none of them is in the room and works now, `lead_where` counts.
- `rules_from`: ids, or whole titles or aliases, of rules; a part of a title is no name here. A rule that is in `rules` too is shown once. One that is also in `rules_on_demand` is shown in full. `rules_from`
  needs `wrap`, like `rules`.
- A name that is no rule does not keep the room from being prepared: the text says which one is missing. `seogo check` warns
  about it, and about somebody in `lead_from` who is not in the room.
- List the rules that only some rooms take in `not_in_bundles` of their source: a rule that no room asks for at the moment is then
  no warning.
- A target that was ended through its event log (a closed room) is not in the `rooms` of `workspace_types`, and `seogo check`
  does not render its bundles. `context_bundle` still gives it to somebody who names it, and the card says that it is closed. A name
  that an open room has too means the open one.

#### Read when needed

`rules` and `docs` are printed in full. A rule or doc that few answers need can move to
`rules_on_demand` or `docs_on_demand`: the text then has its title, one line about it, and the
`node_get` call that reads it.

```toml
[[bundles.cases]]
rules = ["Room etiquette"]
rules_on_demand = [
  "Memory",                                                        # the line is the section's first line
  { name = "Photos", about = "Before you use a photo of a persona." },  # or your own
]
```

```text
## Read when needed
...
- Photos: Before you use a photo of a persona. Read: `node_get(id="Photos", type="rule", docs=["body"])`
```

- Write `about` as the moment to read it ("Before you ..."). An agent decides by this line alone;
  the first line of a section often does not say it. It is cut at 120 characters, `about` never is.
- Keep in full what every answer needs and what must not be missed: who speaks, tone, language,
  things never to do. An agent that does not read a rule in time breaks it without noticing.
- `rules_on_demand` needs `wrap`, like `rules`. A name in both lists is an error.
- `require_docs` looks at `docs_on_demand` too: one that is missing is named, and the room goes on.
- To make only one section of a member doc on demand, move it into a file of its own and list that
  file in the type's `docs`.
- An older seogo refuses these settings; see [compatibility.md](compatibility.md#mixed-versions).

#### A world

Personas who share a workspace also share a background: where they live and work, and who the user is there. Without it
somebody makes up a home in another town than the rest. This background is called the **world**. It can be a company, a
school, a family or a village you made up. seogo has no setting for it and does not know what is in it: the world is a node
that has memories, like a persona, and a rule that says when to read them. The facts are not part of a room's text. An
agent reads them when it needs them, so a new fact counts in every room at once and no room has to be prepared again.

1. The items of the world, each with an id of your choice, and the right to have memories:

   ```toml
   [[types]]
   name = "world"
   label = "{name}"
   [[types.sources]]
   kind = "inline"
   records = [{ id = "world", name = "Reedwater, a village of glass houses" }, { id = "user", name = "The user" }]

   [memory]
   read_only = false
   owner_types = ["person", "world"]
   ```

2. The rule. Copy the section `## World {#world}` of [examples/team/RULES.md](../examples/team/RULES.md) and put the name of your
   world where the example has its own. The name matters: without it an agent does not see that "Where is our
   company?" is about the world. Then add `"world"` to `rules` of the bundle with `wrap` (to each of its `cases`, when it has some).
   Where each rule is a file of its own, as in a folder that `seogo init` made, put the section into `rules/world/RULE.md`, with
   the heading `## World`.
3. The first facts: tell them to an agent, or `seogo memory add --owner world --text "..." --room <room> --actor <who>`.

In a workspace that is in use, do the same in this order: the type and `owner_types`, the first facts, then the rule and its name in
`rules`. So no room is sent to an empty world. `seogo check` warns when the rule is there and no bundle shows it.

- **Another name**: change `name` in the record and the name in the rule. Keep the `id`: the facts belong to it. When it
  is gone, `check` [warns](#memory) and says how to get them back.
- **Remove it**: take `"world"` out of `rules`, delete the section, then the type and its name in `owner_types`. The facts stay in the
  memory store and nobody is told to read them. `seogo check` warns about them until you archive each with `memory_forget`.
- One call reads all items: `node_get(type="memory", filter={"owner": ["world", "user"], "status": "active"}, docs=["text"])`. For
  another item add a record, and its id to `owner` in the rule. The answer has 50 facts at most and says under `next` how to go
  on.
- The items are not personas: they are members of no bundle, so nobody answers as them and no message calls them.
- Keep the rule in `rules`, not in `rules_on_demand`: it is what tells an agent to look.
- Where memory is read-only, leave the line about writing out of the rule.
- No setting here is new, so seogo 0.3.1 reads such a workspace too.

### Changing a name

`node_rename` (or `seogo rename <id> --name "..." --slug ...`) gives somebody, a room or another node with an event log another name everywhere. The id stays, so memories, photos and
relations stay with it. It changes:

- the fields of the node that have the name, in one line of its log, and the fields of others that mention it;
- its folder, the folders of its registered files, and the names of files and folders in them; the registry follows;
- texts: documents of nodes, wiki pages that are not read-only, and files in `[files] roots`, with the Korean particle behind the name;
- memories, also private ones (the answer only counts those). One new memory says when the name changed.

**Nothing is written without a yes.** The first answer lists every word that is part of the name (the given name, the folder name, other spellings) and what is still open. seogo makes up no
spelling in other letters. The second one shows every line, and has the code for `confirm`. A place that may mean somebody else has a number and stays as it is unless `choose` names it.

**What stays:** records of the past, that is texts whose file name or folder begins with a date or that have `date` at their top (`past = ["dated"]` takes them in); read-only wiki pages and
`raw_dir`; files outside these places; earlier lines of logs; git history. `skip` leaves out files, folders and memories. `seogo.toml` is never changed: the answer names the lines.

A persona is found by a former name from then on, with a note who it is now. When somebody else has that name today, both are named. Writes take no former name.

**One word that may be any word.** A whole name with its surname, or of two words, is certain wherever it is. One of a single word, as most rooms have ("Meeting", "Home"), is certain in the log, in the folder of whoever has it
and in paths; elsewhere each place has a number and is asked about. A file with records of another program (`kind = "records"`) is never written: `stays` and `afterwards` name it, and `lost_relations` the relations by name that end with it.

**Folders without a number** (`photos/ada` instead of `photos/0001-ada`): two personas cannot swap them or one take over that of the other at once, as another computer could not tell whose photos are in it. Change them one after the other and let every computer sync in between.
A folder that has files of somebody else is not joined.

Everything changes or nothing: when it is ended in the middle, the next command or start of the server puts the files back, or, when the files are done, finishes the memories. A photo that
another program has open stops it before anything changes. `workspace_undo` takes it back for 7 days, unless something was written there since; then give the old name with `node_rename`.

**Open chats** still have the old name. On a computer with a [connection](#connections) `next` in the answer is the command that tells them: `seogo setup --apply --tell-chats <number> --plan <code>`. It goes to
the open chats of the rooms the persona is in, and of all rooms when a text that every room gets has the name. The first answer says so (`chats`), so one yes is enough. The chat the command runs in
cannot be told and is named instead. The server sends nothing by itself: for 30 days `seogo summary` says how many rooms are left and with which command, on every computer for its own chats.

**Other computers.** git brings the texts. Files that git does not have, such as photos, are moved there by seogo 0.5.0 after `.seogo/moves/`, which has the old and the new path of each registered file (when git has the registry; else of none), right after it receives, and later when something turns up
in the old folder. Nothing is replaced: a file whose place is taken goes to `.seogo/local/moved-aside/`. A registry that git does not have gets the new paths too, for each line whose file is the one in the new place (by its hash, when the line has one); `seogo sync` names the others. Only folders of the one with the new name are moved, by what the ledger and the changes this computer made or followed say they are and were called, and nothing goes
out of or into the memories or a `protected` path; what a list names beyond that stays, and `seogo sync` says so as long as it is there. The names of photos that you chose where seogo asked are written there too: `names_in_git` in the preview. Let every computer sync before you change a name, and upgrade all of them first. Memories that
only one computer has (private ones, a database without export) are changed there with `scope = "memory"` (`seogo rename <id> --memory`).

`seogo rename <id> --left` counts where former names still are. Several at once, also two who swap names: up to 20 in `changes`, or `seogo rename --from names.json`.

### `[persona]`

In a workspace with personas an agent should answer as one of them, always: also a short question, a check or a
report from another agent. seogo tells it so without any setting, in three places:

- a rule at the start of the server instructions, which names the bundle to prepare a room with;
- `prepare` in the answers of `workspace_ping`, `workspace_check` and `workspace_types`, for an agent that calls these
  first. `workspace_types` also names the `rooms` (the first 50; `rooms_more` counts the others). Without a bundle that
  has personas there is nothing to call, and no `prepare`;
- the [card](#the-card-of-a-room) at the start of a bundle.

The rule, `prepare` and the card leave out texts an agent writes to other agents, and agents that were given only a coding task. What a room's own
rules say comes first, e.g. that nobody speaks as a persona there; then the workspace's `instructions`, then this rule.

| key | type | default | meaning |
|---|---|---|---|
| `enabled` | bool | `true` | `false`: agents are told nothing about personas, and bundles have no card. |
| `types` | array of strings | `[]` | The node types that are personas. Empty: the types that are members of a bundle **and** own memories. |
| `basics` | array of strings | `["role", "language", "voice"]` | Fields that say in a few words who somebody is ([basics](#the-card-of-a-room)). |
| `rule` | string | seogo's own | Replaces the rule in the server instructions. `{bundles}` becomes the bundle to call, e.g. `name="session"`. Keep it under 500 characters: some clients promise to read only the start. `prepare` stays as it is. |
| `card` | string | seogo's own | Replaces the lines of the [card](#the-card-of-a-room). |
| `keeper` | string | none | The id of the persona who answers questions about the workspace and changes it for the user ([keeper](#the-keeper)). |

- Nothing is said while no persona is active (for a type with an event log: `active_value`).
- When bundles have members but seogo cannot tell whether they are personas (no memory store, or it belongs to other types),
  `seogo doctor` asks for `types`, or for `enabled = false`.
- When seogo found the types by itself, `seogo doctor` names them. Are they not personas you want to hear from (staff records,
  products with memories)? Set `enabled = false`.
- `seogo init` writes `types` for a workspace of personas. In a folder without personas it also puts in a first persona (Seorangi,
  a librarian cat), a first room and its rules, as plain files that are yours to change or delete: `people.jsonl` and `people/`,
  `rooms.jsonl` and `rooms/`, `rules/` (`common` and `personal` for every room; `work`, `records` and `talk` for the rooms that name them),
  `templates/` for new personas and rooms, and `resources.jsonl` with the picture. This persona is the first
  [keeper](#the-keeper). No later version writes these files again.
- `rules/personal` is the answer to one question of `seogo init` (`--personal`): what personas do when they are asked something about
  themselves that is not written down. `invent`: they decide on something that fits their profile, answer, and keep it as a memory
  with the tag `personal`, without saying so. `ask`: they ask you first. `unknown`: they say that they do not know. `invent` is for
  made-up personas and needs memories that can be written; for real people take `unknown`. Change the text of the rule to change it;
  for single rooms only, take it out of `rules` of the bundle "session" and name it in `rules` of these rooms. With
  `[memory] allowed_tags`, put `personal` in that list. A folder that had personas before gets the rule by hand: a rule like the others,
  named in `rules` of the bundle for a room.
- In a folder where nothing can be written down (`--access read-only`) `rules/personal` and `rules/records` say so instead. When you
  turn writing on later, replace both texts: `seogo guide personal` has those of the first, and for the second write what is worth
  keeping.
- `init` leaves the rest to the first conversation, unless you answer `now`: the world the personas live in (the background everybody
  shares, whatever it is), who you are in it, and `personal`. As options: `--world` takes one of the samples (`company`, `school`,
  `village`, `kingdom`, `ship`; another option replaces that part of it) or your own words, with `--world-name`, `--world-facts`
  (` / ` between several), `--user` and `--call`; `--private yes` for [what stays on this computer](#private-memory). With any of these, or `--personal`, nothing of this is asked, and what you left
  out stays open. The answers are memories, and the rule `rules/world` names the world ([a world](#a-world) says how it works and how
  to change it). The type `world` and the rule are there in every new folder where memories can be written.
- The first interview: with `--access full` the last line of the first room's `ROOM.md` lets whoever answers there offer it, once
  in a conversation and at most twice. What you ask for comes first. After a no, after the second offer or when it is done, the
  line is removed. Say "let's do the interview" at any time, or run `seogo guide interview`: at most seven questions (what the folder
  is for, the world, you, personas, rooms, personal details, what stays on this computer), each of which may be skipped, then a summary, and only after your yes
  is anything written. The card of the room that names the keeper says where the interview is, also when the line is gone. Once something is
  written about the world, or there is a second room, the card leaves the line out by itself and says that the folder is set up; the file keeps it. In a folder
  made with `--rooms` it is offered only where the preparation of the room holds a `room_token`. `seogo guide world` shows the
  samples for a folder that is in use already.
- `--starter` says who is in the first room: `all` (Seorangi, Bori and Dduktak, the proposed answer; `yes` is the same), `one` (only Seorangi) or `no`. Seorangi answers when nobody is called, keeps the folder and offers the interview.
  A folder without the two gets them with `seogo pack import seogo:friends-en --set bori.rooms=01 --set dduktak.rooms=01` (`friends-ko`: in Korean), or say "put Bori and Dduktak in too".
- The field `desk` of a room (`true` or `false`) says where you ask about the folder: the card of that room names the keeper. Before
  you close the first room, set it for another one (`node_update`).
- Every question of `seogo init` has an option (`seogo init --help`), e.g.
  `seogo init --preset personas --starter all --lang en --access full --port 47821`. Without a terminal, what no option says gets the
  proposed answer, but writing stays off unless `--access` turns it on.
- Somebody else's world, personas and rooms can come in as a [pack](#a-pack-of-somebody-else).
- seogo 0.3.1 and earlier refuse a config with `[persona]`. Add it only when every computer that uses the workspace has a later
  version ([compatibility.md](compatibility.md#mixed-versions)), and raise `min_seogo` with it. Without the table nothing
  changes for them.

#### A pack of somebody else

A [pack](pack-format.md) is a made-up world with its personas and rooms, as a folder, a zip or a folder in a public repository on GitHub. Two ways to take one in:

```sh
seogo pack import tidewater.zip --into my-village   # a new folder (or: seogo init my-village --pack tidewater.zip)
seogo pack import tidewater.zip                     # into the folder you are in
```

**There are always two calls.** The first one changes nothing. It checks the whole pack, shows who and what would come in, the lines that a person should look at and the path of a file
with the whole text, and gives a code. The same command with `--confirm <code>` (for `init`: `--pack-code <code>`) does it. The code is for this pack, these choices and the folder as it is; it
works once, for 30 minutes. When anything changed, the command shows everything again with a new code. At a terminal seogo asks instead. Nothing skips the question, and a pack
that is [refused](pack-format.md#what-is-refused) gets no code.

The yes can be given in a chat. A folder with the line `approval = "terminal"` in its own `[permissions]` wants it in a terminal (`seogo approve <code>`); a folder without that line does not,
although `terminal` is what other writes take then.

**The answers may ask for something first** (`needs`), and give the code only after that:

| option | |
|---|---|
| `--set <key>.name=<name>`, `--set room:<key>.name=<name>` | another name for somebody or a room, when the name is taken. Names, other names and ids of everybody who is or was here count, and rooms in `[permissions]`. Nobody is written over. |
| `--set <key>.<field>=<value>` | a field that everybody in the folder has and the pack does not say, such as `emoji` |
| `--without <key>,room:<key>` | leave somebody or a room out |
| `--world add\|skip` | the folder has a world of the same name: is it the same one? |

**What comes in:**

- Personas and rooms get the next free numbers, and folders such as `people/0002-person`: no text of a pack is part of a path. Their lines in the logs have `_from_pack`, which says the pack, its author, version and
  fingerprint, and who it was there. So a later version of the same pack leaves out who is here already.
- The facts of the world become memories of `world`, and who the user is becomes one of `user`, unless it is written down already. **Two worlds are never mixed:** a folder with
  another world gets the personas and rooms only. For the world too, take a new folder.
- No rule, no setting and no right comes from a pack. Rooms are made from the template of the folder.

**`workspace_undo` takes all of it back at once,** for 7 days, while nobody changed it. Whoever came in is not deleted then: they are personas who left, their files stay, and the facts are archived. In a folder that asks
for `node_end` (as `seogo init` makes it) the undo asks too.

A new folder is made beside its place, checked as `seogo check` does it, and then gets its name: it is there as a whole or not at all. It takes `--lang` (else the language of the pack), `--access` (else `full`) and `--memory`;
with `init` also the other options, but not those about the world. Its place has to be free or an empty folder, and not in another seogo folder.

**An address** is `https://github.com/<owner>/<repository>`, or `.../tree/<branch>/<folder>` for a folder in it. Nothing else is taken, and nothing that needs a login. seogo asks GitHub which commit the branch is at and gets the files of that
commit with `curl`: at most 50 MB for the whole repository, in at most 2 minutes. The answer and `_from_pack` have the address with the commit (`source`). The command does this, not the server. From then on it is like a file that you downloaded:
the same checks, and the same code before anything comes in.

When a server runs for the folder, the command hands the work to it. It has to be of this version: restart it after an upgrade.

When a fact of the world was in two packs, and one of these was taken in, undone and brought back by an undo of the undo, the undo of the other one archives the fact for both. Write it down again then.

#### A pack for others

```sh
seogo pack export --people Sora,Ben --author "Little Lighthouse" --license CC-BY-4.0
```

Without `--people`, `--room` or `--world-only` everybody who works is in it, with the rooms and the world. The first call makes nothing. It shows everything that would be in the pack, asks for what is open (`needs`, answered with `--set`), writes the
whole text into a file for you to read, and gives a code; the same command with `--confirm <code>` writes `<home>/seogo-packs/<id>.seogo-pack.zip`, or `--to <file or folder>`. A file that is there is never replaced, and no pack is written into a seogo folder.

- **In a pack are only:** names, roles, emoji, ways to talk and other names, the texts of personas (`PROFILE.md`, `NOTES.md`), what a room is for, pictures, and the facts about the world. Each fact is shown.
- **Never in it:** memories of personas or about you, private memories, rules, settings, tokens. The finished file is opened again and checked as an import does it, and searched for what is in your memories. When a text of a persona repeats
  something about you, nothing is made. A short memory (`Likes tea`) may be the same by chance, so there seogo only asks. It finds the same words, not the same thing in other words: read the text before you say yes.
- **Pictures** lose the place, the camera and the time. seogo asks whether they are drawn, made by a program, or photos; a photo comes in only when you name it (`--photos <id>`).
- Before you give it away: a real person has to agree, and a character out of somebody else's work is not yours to give. seogo asks, and cannot know.
- **`.seogo/pack-map.toml`:** in a folder that you built yourself seogo may ask which type is that of the personas, or which file is the profile (`--map profile=CARD.md`). It keeps the answers there. Nothing else is in the file, older versions pass over it, and it can go to your
  other computers with git.

#### Backups

```sh
seogo backup                                    # the whole folder
seogo backup --people Sora,Ben                  # only them, with their memories
seogo restore <backup> --into <new folder>      # everything, as a new folder
seogo restore <backup> --people Sora            # Sora, into the folder you are in
```

**`seogo backup`** writes one zip to `<home>/seogo-backups/`, or to `--to <file or folder>`, never into a seogo folder and never over a file. It is one new file on your computer, so it asks only when something is open (below). It works while the server runs, and nobody has to wait for large pictures.

- In it: the texts, the logs, the registry, registered pictures and files, `seogo.toml`, `.seogo/setup.toml`, and all memories that are not private. In the answer: how much there is, which registered files were not on this computer, and what was left out and why.
- Never in it: tokens, `.seogo/local/`, the history of git, files whose name says that they hold a secret, programs, links, and files that seogo does not know (`left_out` counts them).
- `--room`, `--world-only`; `--pictures portraits` (with references and expressions) or `none`. Above 2 GB of registered files seogo asks which of them you want.
- **Memories that git leaves out.** When a rule in `.gitignore` keeps some memories out of git and not the others, somebody may want them private, so seogo asks before they are in a backup: `--hidden-memories in` or `out`. The question names the owners and how many, never a text.
  A folder that keeps no memory in git at all (a rule such as `/memories/`) is not asked about, only told so in `notes`. A rule that names an owner (`/memories/0002/`) is, also when nobody else has memories yet. Nor is a folder without git asked about, or a file that git has although a rule names it. Owners with `memory = "private"` are not counted: they stay out anyway. `seogo doctor` says it too, `seogo export` in its `note`, and `seogo pack export` marks such a fact about the world with `"git": "left out"`.
- **For a scheduled backup:** a question ends with exit code 1 (so do those of `seogo restore` and of `seogo pack`), `"ok": false` and `needs`, and nothing was made. Give the answers with the command: `seogo backup --pictures all --hidden-memories in`.
- **Private memories stay out, and their number is said**, also those in an older memory store that a `seogo migrate` left in the folder (`left_out` counts what was left out for that, and names up to 20 of the files whose name is not the number of a memory: look there when a text of your own is missing). `--private` puts them into a second file, `<name>.private.seogo-backup.zip`, after a yes. **It is not encrypted.** Keep it where only you can read it.
- **It is for you alone.** It has what is known about you. For others make a [pack](#a-pack-for-others).

**`seogo restore`** always shows first what would happen and gives a code, as with a pack.

- **The whole folder comes back only as a new one.** No command replaces a folder that is in use. Afterwards `seogo setup` prepares it, and rooms get new tokens. No command of its `.seogo/setup.toml` runs before you say so there. Its port is that of the old folder: when both are used,
  change one.
- **`--people` brings personas into the folder you are in**, also out of a backup of everything. Who is missing here comes back with the same number, or with the next free one when somebody else has it. Whoever left is asked about (`--back yes`, or `no` for only what is missing of them). For whoever is here, missing
  texts, pictures and memories come in.
- **What is here stays.** Texts that are not the same are shown, and only `--take <path>` puts in the one of the backup (`--take all` for every one of them). Of a memory that both have, the later version stays, and what was archived here stays archived.
- **Private memories** come from their own file: `seogo restore <that file>` in a folder that has private memory for these owners.
- **What was deleted for good stays deleted.** This computer remembers the numbers of private memories that were deleted for good, for all of its folders, and every later backup has them too. Two things cannot be prevented:
  - On another computer that has only a private backup from before the deletion, the memory comes back: nothing there says that it was deleted. Delete such backups too.
  - A picture that was deleted for good comes back when a backup from before is restored as a whole new folder. `--people` does not bring it back into the folder that it was deleted in.
- One `workspace_undo` takes all of it back, for 7 days: personas who came are personas who left, their files stay, and memories are archived or as they were.
- seogo remembers which backups this computer made. **For every other one it says so:** a backup has rules and settings that agents will follow, so open none of somebody you do not trust.

#### Faces above the answers

A persona can answer with their small picture above the name label. The room card has a line for each speaker with a [portrait](#resources), `![<name>](<path of the small picture>)`, ready to be copied.

- It is on where the text of a rule that the room gets, or the document of the room, has the comment `<!-- seogo:faces -->`, and off where it has `<!-- seogo:no-faces -->`. The room counts before the rules. New folders have the
  first one in the rule `common`; a folder from before has none, so nothing changes there until somebody adds it.
- In a chat say "leave the faces out", "not in this room" or "put them back"; how is in `workspace_guide(topic="faces")`. The comments are in files that git has, so every computer and every new chat follows them.
- Only chats that show pictures get them: the text that `seogo setup --connect` writes for a bot says that its chats do. An agent without that sentence leaves the line out. A bot from before gets the sentence with the next `seogo setup --apply`.
- seogo makes the picture (160 x 160, webp) on each computer in `.seogo/local/faces/`, which git does not get; its name says whose it is, because a chat shows that name while it loads the picture. Which part of the portrait it shows can be [chosen](#face-and-made) (`face`). Somebody without a portrait, or with one that cannot be read, has only the label. When this computer has chosen other pictures for its panel (`--panel-picture`), the card has those.

<a id="expressions"></a>**Expressions.** Somebody with a portrait can have other faces too, and answers with the one that fits: smile, thinking, surprise, or names of your own. The line in the card then ends with them, `![Mira](.../0002-mira-1a2b3c4d.webp) | smile, surprise, thinking`, and the card says
once how to use them: `.smile` before `.webp`. Whoever answers chooses, and only when the mood is clear; for plain facts and for sad or grave matters it is the plain face.

- They are registered pictures of the kind [`expression`](#the-kind-for-expressions); the list of them is the setting. Somebody without any has the same line as before, to the byte.
- They are on. "Leave out the expressions" in a chat turns them off and keeps the faces and the pictures: the comment `<!-- seogo:no-expressions -->` in the text of a rule or of the room, as for the faces. `<!-- seogo:expressions -->` in a room turns them on there when the rules say no. Where the
  faces are off, there are no expressions either.
- The small pictures of one persona are a set: when one of them changes, all of them get another name, so that no chat shows an old one. At most 12 expressions of a persona are in the card. One that cannot be read is not named. The panel shows the plain face.

#### The keeper

One of the personas can keep the workspace: they answer questions about it, and add personas, rooms and rules when the user asks.
The value is an id, so a new name changes nothing.

```toml
[persona]
keeper = "0001"

[[bundles.cases]]                        # of the bundle that is asked for, or of the one it wraps
when = { field = "id", eq = "01" }       # the room where the user asks for changes
keeper = true
members = ["<-in_room"]                  # and all else this room needs: see below
docs = ["PROFILE.md"]

[[bundles.cases]]                        # the other rooms
members = ["<-in_room"]
docs = ["PROFILE.md"]
```

- A room gets the first case that fits and nothing of the others. So when the room has a case already, add the one line
  `keeper = true` to it; a new case repeats everything of the one the room had before (`members`, `docs`, `rules`, ...).
- The card of that room then says who it is, also when they are not in the room, and how to load their texts.
- While nobody is chosen, or the persona has left or is resting, the card names the one who leads the room (`lead_from`,
  `lead_where`). `seogo doctor` says so.
- It gives no right to write: that is a matter of [roles](#permissions).
- The tool `workspace_keeper` hands the job over. It changes only this value in `seogo.toml` and keeps comments and order; when it
  cannot be sure of that, it writes nothing and says which line to change by hand. The new keeper must work now.
  `seogo commit` takes this change also when `[commit] paths` does not list the file, so that the other computers get it.
- The tool needs a role with the group `workspace`, and is not listed when no role has it. In a workspace with
  `[[permissions.rooms]]` it always needs the token of such a room, whatever `default_role` may do.
- The keeper cannot be ended (`node_end`) before somebody else took over. `node_suspend` works, and its answer says that nobody
  keeps the workspace then.

### `[memory]`

| key | type | default | meaning |
|---|---|---|---|
| `backend` | string | required | `markdown` (one file per entry, `<path>/<owner>/<id>.md`) or `sqlite`. |
| `path` | string | required | Folder (markdown) or database file (sqlite), workspace-relative. The database stays on its computer; `seogo commit` writes its entries as files to `<name>-export/` next to it (`memory.db` -> `memory-export/`) and commits those, all of them with the first commit ([DESIGN.md 2.9](DESIGN.md#sqlite-and-git-the-export-folder)). |
| `read_only` | bool | `true` | Memory writes are disabled unless this is `false`. |
| `owner_types` | array of strings | required | Node types that may own memories. |
| `node_type` | string | `"memory"` | Type name of memory nodes in the graph (must not clash with a type). |
| `owner_relation` | string | `"about"` | Relation from a memory to its owner. |
| `update_mode` | string | `"append"` | `append` (an update archives the old entry and adds a new one) or `replace` (text changed in place). |
| `allowed_tags` | array of strings | `[]` | If set, tags must come from this list. |
| `max_chars` | integer | `500` | Maximum length of one entry. |
| `active_heading` | string | `"Active"` | Section heading of the older per-owner Markdown layout. |
| `archived_heading` | string | `"Archived"` | Same, for archived entries. |
| `import` | table | see below | How `seogo import` reads legacy memory files. |
| `sqlite_sync` | string | `"idle"` | sqlite backend in a server: `idle` (the server works on a copy of the database in memory and writes its changes to the file when idle, timed by this computer's [`[idle]`](#local-config) settings, and at shutdown) or `immediate` (every read and write uses the file). Command-line tools always use the file. See [DESIGN.md 2.9](DESIGN.md#29-memory-store-and-backends). |

A memory belongs to the id of its owner. When no node of `owner_types` has that id any more (it was changed, the node was deleted, the
type was taken out of `owner_types`), the memory is still stored, but no bundle shows it. `seogo check`, `workspace_check` and
`seogo doctor` warn about active ones, with their number and ids (`lost_memories` in the JSON); it is never an error. Give the owner
its old id again, or move each entry: `memory_add` to the right owner, then `memory_forget` the old one. Somebody who left is still
there, so their memories do not count.

`[memory.import]`:

| key | type | default | meaning |
|---|---|---|---|
| `docs` | array of strings | `[]` | Owner docs read by default (e.g. `["MEMORY.md"]`). |
| `split_docs` | array of strings | `[]` | If an owner has any of these docs, they are read instead of `docs`. |
| `sections` | table | `{}` | Section heading -> tag. |
| `doc_tags` | table | `{}` | Doc name -> tag for entries without a mapped section. |
| `skip` | array of regexes | `[]` | Bullets matching any of these are placeholders, not entries. |
| `dated` | regex | `'^(\d{4}-\d{2}-\d{2})\s+(.+)$'` | A dated bullet; group 1 is the date, group 2 the text. |

#### Private memory

What the user says about health, money or family should often not travel with the folder. The memories of an owner that is marked
**private** stay on this computer. It is a field of a record of that owner, so there is no new setting:

```toml
[[types]]
name = "world"
label = "{name}"
[[types.sources]]
kind = "inline"
records = [
  { id = "world", name = "Reedwater, a village of glass houses" },
  { id = "user", name = "The user" },
  { id = "user-private", name = "The user, on this computer only", memory = "private" },
]
```

`world` has to be in `owner_types`. A folder that `seogo init` makes has the owner `user-private` from the start, and asks (`--private yes|no`, or the first
interview) whether personas should use it. After a yes a section at the end of the rule `world` tells them what belongs there. In a folder
that is in use, add the record and put in that section; `seogo guide private` has the text and says where. The field works only on records
in `seogo.toml`. Where it comes from a file or an event log, seogo writes no memory for that owner and `seogo check` says why.

**What seogo does with it**

- **Git never gets it.** `seogo commit` and `seogo sync` leave the entries out, whatever `.gitignore` and `[commit] paths` say, also of the committed copy of a
  SQLite store, and no commit message names them. Before the first entry is written, seogo puts a `.gitignore` with `*` into the owner's folder and a rule into
  the `.gitignore` of the workspace, which also hold for `git add -A` and for older versions. When git would take the file all the same, nothing is written.
  `git add -f` cannot be stopped: `seogo check` then has an error, and `seogo sync` does not push as long as a commit that is not pushed yet has such a file.
- **It shows only to who asks for it.** `memory_search`, `memory_list`, `node_search`, `node_get` over a type, the bundle of a room, `workspace_undo` and
  `seogo memory review` leave the texts out; an answer says that something was left out. `memory_list(id="user-private")` reads them.
- **An update replaces the text**, also with `update_mode = "append"`. The text before stays only in the undo record of this computer, for up to 7 days.
- **Delete for good:** `memory_forget` with `purge=true` and a `reason` shows what goes and gives a code; the same call with `confirm` deletes the entry, its older
  versions, the undo records, the kept answers, what waits, the free space of the database, and the copy in the mirror. Only the id is kept, so that no
  other copy brings it back. `left` in the answer names what could not be cleaned. The chat itself, backups and copies you made are not in seogo's reach.
- **The normal `seogo export` leaves it out** and says how many. `seogo export --private-only --to markdown:<folder>` makes a copy to carry to another computer, where
  `seogo migrate --from markdown:<folder> --to <store> --merge` adds it.
- **The mirror gets it only after a word of its own**, because that folder may be in a cloud: `seogo mirror --private yes` on each computer, for the mirror folder it has
  now. `--private no` ends it; copies that are there stay. A SQLite store is not copied: use the export.

**What it is not**

- **Not encrypted, no secret store.** Every program that runs as you can read the files, and backup programs copy them. Passwords do not belong there.
- **Not hidden from a room.** Every room and agent that can read memories can read these. A room says its own name, so leaving some out would only look safe.
- **There is one copy.** `git clean -fdx` deletes ignored files, so it deletes private memory. `seogo doctor` says once when there is no copy.
- **It does not work backwards.** Marking an owner that has memories in git takes them out of the next commits, not out of the history:
  `seogo check` names the files that git still has.

**To take an owner's memories out of git**

1. Let every computer run `seogo sync`.
2. Add `memory = "private"` to the record and run `git rm -r --cached memories/<owner>`. **Commit both together, in one commit.** With only one of the two, the sync
   of another computer fails, or its new entries of that owner go into git.
3. Get the commit on the other computers with `seogo sync`. The files stay there too, with the last text that was in git.

git deletes a file on every computer that gets such a commit, and on the first computer as well when a rebase makes the commit again. `seogo sync` leaves the private
files where they are ([the same for other files that go out of git](#receiving-from-other-pcs)). A plain `git pull` is without this care: it deletes the files, and only git's history has them then.

### `[permissions]`

| key | type | default | meaning |
|---|---|---|---|
| `default_role` | string | `"reader"` | Role of a request without a room grant. `reader` is built in (reads only) unless a role of that name is defined; any other name must be a defined role. |
| `roles` | array of tables | `[]` | Roles (below). With no roles at all, only reads are allowed. |
| `rooms` | array of tables | `[]` | Rooms that get a role with their room token (below). |
| `room_tokens_file` | string | this workspace's own file | File outside the workspace mapping room tokens to room names (`token = "room"` lines). Default `<config dir>/workspaces/<folder>-<hash>.rooms.toml`. `%APPDATA%`-style variables are expanded. `seogo token --room <name>` creates entries (under a lock next to the file). A path inside the workspace is refused when the config loads, and a file that does not parse or holds a value that is not a token is never rewritten. |
| `require_room` | bool | `false` | Write tools must name the calling room. |
| `confirm` | array of strings | `[]` | Operations that need a confirmation: a write tool name or `tool:variant`: `node_create`, `node_update`, `node_update:replace`, `node_end`, `node_end:purge`, `node_restore`, `node_suspend`, `node_resume`, `node_rename` (also when only `node_update` is named), `resource_register`, `resource_update`, `resource_delete`, `resource_delete:purge`, `wiki_ingest`, `wiki_page_create`, `wiki_page_update`, `wiki_page_archive`, `wiki_page_move`, `workspace_keeper`. Unknown names are an error. The names from before the tool rename (`node_replace`, `node_delete`, `node_delete:purge`, `page_create`, `page_update`, `page_archive`) still work; `seogo check` warns. |
| `approval` | string | `"terminal"` | How `confirm` operations are approved: `terminal` (a person runs `seogo approve <code>` in an interactive terminal) or `code` (resending the dry-run code is enough; the agent has the code, so it can approve by itself, and only its instructions stop it. Use `terminal` when you need a hard guard). |

`[[permissions.roles]]`:

| key | type | default | meaning |
|---|---|---|---|
| `name` | string | required | Role name. |
| `groups` | array of strings | required | Tool groups: `read`, `memory`, `persona`, `resource`, `wiki`, `workspace` (only [`workspace_keeper`](#the-keeper)). |
| `types` | array of strings | `[]` (all) | Node types this role may write with persona tools. |

`[[permissions.rooms]]`:

| key | type | default | meaning |
|---|---|---|---|
| `room` | string | required | Room name sent by the client. |
| `role` | string | required | Role granted when the room token matches. |
| `token_optional` | array of strings | `[]` | Tool groups this room may use without its token (with the default role). Empty: every write from this room needs the token (over MCP: the connection binding or `room_token`; on the CLI: `seogo memory add --room-token` or `SEOGO_ROOM_TOKEN`). |

Room tokens prevent mistakes and false claims; they are not a security boundary against
programs running as the same OS user.

### `[write]`

| key | type | default | meaning |
|---|---|---|---|
| `enabled` | bool | `false` | Master switch for persona, resource and wiki writes (memory writes depend on `memory.read_only`). |
| `audit_log` | string | `".seogo/local/audit.jsonl"` | Audit log (JSONL), workspace-relative. |
| `docs` | table: type -> array | `{}` | Docs that write tools may change, per type. |
| `templates` | table: type -> (doc -> path) | `{}` | Templates rendered on `node_create` (`{id}`, `{date}`, written and derived fields). |
| `purge` | array of strings | `[]` | Types whose nodes may really be deleted (otherwise delete means end/archive). |
| `notices` | table: type -> string | `{}` | Message returned after writes to a type (e.g. "regenerate the index"). |
| `protected` | array of strings | `[]` | Extra workspace-relative paths write tools never change. `.git`, `.seogo` and the config file are always protected. |

### `[resources]`

| key | type | default | meaning |
|---|---|---|---|
| `registry` | string | required | Append-only registry (JSONL), workspace-relative. |
| `kinds` | array of tables | `[]` | Resource kinds (below). |
| `node_type` | string | `"resource"` | Type name of resource nodes. |
| `import_roots` | array of strings | `[]` | Folders outside the workspace that a `source` may lie in, e.g. where a chat program puts pictures (variables expanded). Empty: sources must be inside the workspace. A source must not be a symlink itself and must resolve to a file inside the workspace or one of these folders; relative sources may not pass through any symlink. Files in protected paths (`.git`, `.seogo`, the config file, `[write] protected`) are never copied. |
| `max_bytes` | integer | `104857600` (100 MiB) | Largest file that is copied into the workspace (`mode = "copy"`, and what is [kept](#keeping-a-photo)). A file that is registered where it lies may have any size. |
| `catalogs` | array of tables | `[]` | Lists of files that something else keeps, see below. |

`[[resources.catalogs]]`: a JSON file that lists files, e.g. an index of photos a script writes. `resource_list`
with `kind` = the name of the catalog finds entries (`where`) and picks some at random (`pick`), so
the files need no entry in the registry. The JSON file is read on every call and never written; answers
hold paths, not contents. A catalog is separate from `[files]`: a listed file in a folder that `files.exclude`
closes is shown with its path too. Picked files (no videos, 20 MiB together) are read once in the background, so
the client opens them from memory.

| key | type | default | meaning |
|---|---|---|---|
| `name` | string | required | The `kind` for `resource_list`. Not the name of a resource kind. |
| `file` | string | required | The JSON file, workspace-relative. |
| `items` | string | required | Where the entries are: keys joined with `.`, `[]` for each array, e.g. `"people[].photos[]"`. |
| `path` | string | `"path"` | Field with the path of the file: absolute or workspace-relative. A file outside the workspace is not picked. |
| `owner` | string | none | Field with the node id of the owner. Allows `id` in `resource_list`; picks take turns over the owners. |
| `label` | string | none | Field with the text that belongs under the file. |
| `fields` | array of strings | `[]` | Other fields an answer shows. `where` takes `path`, `owner`, `label` and these, and refuses a field that is not named here. |
| `names` | table | none | Field = key of a table `{value: other name}` at the top of the JSON file; `where` then takes both names. |

A field is looked up in the entry first, then in the objects around it. `seogo check` warns when the list cannot be
read, has nothing at `items`, or has no entry with a field that is named here. `[resources]` needs its `registry` also
when only catalogs are used; the file need not exist. `workspace_types` tells agents the names of the catalogs.

```toml
[[resources.catalogs]]
name = "photo"
file = "photos/index.json"        # {"scenes": {"cafe": "Café"}, "people": [{"id": "0001", "tag": "Ada", "photos": [{"path": "...", "scene": "cafe"}]}]}
items = "people[].photos[]"
owner = "id"
label = "tag"
fields = ["scene"]
names = { scene = "scenes" }
```

`kinds` entries:

| key | type | default | meaning |
|---|---|---|---|
| `name` | string | required | Kind name. |
| `mode` | string | `"link"` | `link` (register an existing workspace file) or `copy` (copy into `store`). |
| `store` | string | none | Where new files go, e.g. `"{_path}/files/{file}"` (`{file}` and owner fields): the copies of `copy`, and of `link` the photos that are [kept](#keeping-a-photo). |
| `owner_types` | array of strings | `[]` | Node types that may own this kind. |
| `local_only` | bool | none | `true`: these files stay out of git; `false`: they belong in it. When git does something else, the answer of `resource_register` (`git`) and `seogo check` say so, and `seogo commit` leaves out a `true` file that git does not have yet. Of a kind with `false` it also takes the files that are only registered (`mode = "link"`), and nothing that lies next to them; see below. Without it nothing is looked at. It makes no rule: see below. |
| `single` | bool | `false` | An owner has one of these at a time, e.g. a portrait. A new one archives the one before in the same write; its file stays, and `resource_update` with `status = "active"` brings it back. A copied file gets the beginning of its hash into its name (`face-1f3a9c02.png`), so two computers that each choose a `face.png` have two files; `store` needs `{file}`. |
| `use` | string | by the name; for `portrait` also the first kind with `single` | What the [guide](#resources) for pictures uses the kind for: `portrait` (needs `single = true`), `reference`, or `photo` (needs `mode = "link"`). For kinds with names of your own, such as `face`. One kind for each. |
| `fields` | array of strings | `[]` | Values kept with each file, e.g. the scene of a photo. `resource_register` and `resource_update` take them as `fields` and refuse other names. A name cannot begin with `_`, and none that seogo writes itself (`id`, `path`, `kind`, `status` ...); what seogo adds later begins with `_`. |
| `owner_fields` | array of strings | `[]` | Fields of the owner, e.g. the name, that `where` takes and that `resource_list` shows when it is called with `where` or `pick`. |

`resource_list` with `kind` and `where` or `pick` finds files of that kind, or some at random, as it does in a catalog. `where`
takes `path`, `owner`, `id`, `description`, `checked`, `checked_by`, `media.seconds`, `media.width`, `media.height`, `fields` and `owner_fields`. When nothing matches, the answer names up to 20 values
that the fields do have. So the registry is the list of photos, and no script has to keep one. With `pick` and without
`id` the files of those who left or rest are not drawn.

**What a picture shows** is its `description`, so that an agent speaks of a picture without opening it each time. A text that is only the name of the file, a value of
`fields`, the name of the owner, or the same unchecked text on several files is none. For each picture `resource_list` answers:

| in the answer | meaning |
|---|---|
| `describe` | `none`: there is no description. `changed`: the file is not the one the description is of. A list compares the size, `pick` also reads the files it draws (20 MiB together). Left out when there is nothing to do. |
| `checked`, `checked_by` | When and by whom the picture was looked at for its description. A kind's own `fields` of these names win. |
| `description_sha` | Names this description, for `expect_sha`. |
| `next` | What to do about those with `describe`, and that the others are not opened: to show one, a line `![](absolute_path)` in the answer is enough. When the list goes on, it is in `next.describe`. It depends on whether something may be written here. |

`resource_update` writes it, one picture at a time: `text` (all of it) or `add` (behind it, as a new line), and `checked = true` when the writer
looked at the file. Once a description is checked, a change needs `expect_sha`, so nobody writes over what they did not read. Without `checked` the
check stays as it was: that is for what the user says and no picture shows. The registry keeps every description there was; `history = true` tells the last 20 of each file (`descriptions`).

`text` finds pictures: every word has to be in the description or a value of `fields`, as in `node_search`, also as a part of a word. `describe` takes
only those with `none`, `changed` or `done` (a description of the file that is there). `matches` is their number; the answer has the first 10 unless
`limit` says more. The descriptions are in the registry and come with git, so this works on a computer without the photos: they have `exists: false`.
`node_search` names no registered files, only how many match, unless `type` asks for them.

A catalog whose files are registered too has this under `registered`. When `resource_register` takes files from a catalog, it also takes `description`,
`checked` (`YYYY-MM-DD`), `checked_by` and `checked_sha256` of an entry. The check only counts when the hash, if there is one, is that of the file; when it is not, the description comes along and the picture is `changed`. So is one whose file is replaced (`replace_with`). Files that are registered already stay as they are.

**Many files at once.** `resource_register` takes a folder as `path` (also what is in folders below) or a pattern
(`media/photos/ada/*cafe*`), for kinds with `mode = "link"`. `media` says which files are meant: `image`, `video`, `audio` or `pdf`. Without it these are the ones that
are like all that are registered of the kind, else images; a pattern whose last part has a dot (`*.pdf`) says it itself. The answer names it (`media`), and the others under `skipped`. With `catalog` = the name of a catalog it takes the files that catalog
lists, with their owners and those of their values that the kind has in `fields`. The files stay where they are. One call
registers up to 500 files in one write and, when a server does it, reads for at most 20 seconds; `left` says how many remain, and the same call again goes
on with them. Left out, with the reason and their number in `skipped`: files that are registered or were archived, a second
file with the same content, links, hidden files and protected paths. `dry_run` shows all this first.

<a id="keeping-a-photo"></a>**Keeping a photo.** For a kind with `mode = "link"` and a `store`, `resource_register` also takes a picture that is somewhere else:

```json
{"id": "0001", "kind": "photo", "source": "inbox/IMG_1.jpg", "text": "Ada at a table by the window", "checked": true, "fields": {"scene": "cafe"}}
```

One call makes a smaller copy, puts it in its folder as `<date>-<name>-<hash>.webp` (`name`, or that of the original), registers it and writes down what it shows. The original is
neither moved nor changed. A `store` with a field that the owner does not have is refused: it would be one folder for everybody. Up to 20 pictures go into `pictures`, each with `source` and, if they differ, `id`,
`fields`, `text`, `checked` and `name`; one that fails does not stop the others. A server begins no new one after 20 seconds; the same call again goes on with those that say `left`.

| the file | what is kept |
|---|---|
| JPEG, PNG | A webp of the same size that looks the same, or for a PNG one without any loss when that is smaller, the right way up, with the colour profile and without place, camera and other metadata (`converted`, `metadata: "removed"`). When that would be bigger, a JPEG stays the same picture without this metadata, and a PNG stays as it is unless it has a place in it. |
| SVG | A webp of it, its longer side with 1024 pixels, and the SVG beside that as its source: [pictures from an SVG](#pictures-from-an-svg). |
| webp, GIF, HEIC, AVIF, a PNG that moves, a CMYK JPEG | The file as it is, with all that is in it (`metadata: "kept"`). |
| cut off or damaged, no picture, a side over 16,383 or more than 108 million pixels (12000x9000 takes about half a minute and 1 GB of memory, two minutes when the computer is busy; a picture gets a minute, a big one up to four and a half) | Nothing. |

- **Where it was taken.** Unless the kind has `local_only = true`, others may see the file in git. So a file that says where it was taken, or where that cannot be read (HEIC, AVIF, a file whose parts do not go on to its end), is refused when it
  cannot be converted. With `local_only = true` it is kept as it is.
  seogo looks for coordinates and for the fields that name a city, a state or a place (XMP, and IPTC in a JPEG). A place in a caption or a title is not looked at.
- **Git.** With `local_only = true` nothing is written while git would take the file; the answer has the rule for `.seogo/setup.toml`.
- **The same photo again**, of the same persona and kind, is not kept twice: `already` names the one that is there. One that was taken out is told with its reason (`removed_before`).
  When it is registered but its file is not on this computer (a photo that git does not have, kept on another computer, or deleted by mistake), the same copy goes back to its place (`restored`). A copy that turns out different, as another version of seogo makes it,
  is not written: the answer is an error that says the file is not here and the original must not be deleted. So it is when another file lies at its place, because somebody changed it or it is damaged: seogo compares the hash. To know a photo again the registry has
  the hash of the original (`_from`). A copy that another program made earlier is another file, so its original is not known.
- **Another file in the place of a photo or a video**: `resource_update` with its `id` and `replace_with`. The new one is kept like every other, with an id of its own, and has the description and fields of the one before
  unless you give others; that one is archived. Only one in use can be replaced: of an archived one the answer names the one that has its place. The file of the one before stays as it is, also when it is damaged. When the very same file is only missing, it goes back to its place.
- A picture from outside the workspace has to lie in one of the `import_roots`.

<a id="pictures-from-an-svg"></a>**Pictures from an SVG.** An agent that can write SVG can draw a persona whom somebody made up; `seogo guide photos` says how. Chats and the panel show no SVG, so seogo makes a webp of it, registers that, and keeps the SVG beside
it with the same name and the ending `.svg`. It does so for a kept photo and for copies (`mode = "copy"`) of the kinds `portrait`, `reference` and `photo`, by their name or their `use`, and [`expression`](#the-kind-for-expressions), by its name. Every other kind, e.g. one for logos, and a file that is
registered where it lies keep an SVG as it is. What is in the file counts, not its name.

```json
{"id": "0002", "kind": "portrait", "source": "inbox/mira.svg", "face": [240, 120, 520], "text": "Mira, with a red scarf", "dry_run": true}
```

- **Look first.** The answer has `look_at`, also with `dry_run`: `picture` and `small_face`, the paths of the webp and of the small picture that chats would show. What is not registered yet lies in `.seogo/local/drafts/` for 30 days, the last 200.
- **What may be in it:** `svg`, `g`, `path`, `circle`, `ellipse`, `rect`, `line`, `polyline`, `polygon`, `defs`, `linearGradient`, `radialGradient`, `stop` and `clipPath`, with a `viewBox` (or `width` and `height`), colours and lines as attributes, and `url(#name)` of something in the same file.
  Everything else is refused with its line and column: scripts, `style`, text, pictures, `use`, filters, animations, addresses, a DOCTYPE. So is more than 64 KB, 500 elements or 16 of them in each other, a side more than 8 times the other one, a `clip-path` on or inside a `clipPath`, and a picture that takes longer than 5 seconds or, on Windows and Linux, more than 512 MB of memory. Nothing is written then.
- **The source goes with its picture**: into the archive and back, to a new name or another computer, into git or not, into a [backup](#backups), and away when the picture is deleted for good. `replace_with` a new SVG replaces both; with another picture the SVG goes. An SVG that somebody changed beside the picture, or that is registered elsewhere too, stays, and the answer says so. Answers name it in `source` (`absolute_path`, `exists`,
  and `old` when the picture is another one than was made of it). It is no file of its own, and a [pack](#a-pack-for-others) has only the picture.

<a id="somebody-new"></a>**Somebody new, with pictures.** Say "make me somebody new", and the agent reads `seogo guide newface`, which gives it one step at a time: the looks, three candidates, the whole body and a name, the expressions smile, thinking and surprise, a scene, and the last yes. It draws the pictures as SVG, has them made by [another agent](#pictures-by-another-agent) that can, or takes yours.
It needs a program that can run commands and a chat that shows pictures; without these it makes the persona as before (`seogo guide person`). For somebody who is here already, or with pictures of your own, [see below](#pictures-for-somebody-here).

The agent runs `seogo newface`, and you need not. Each command writes down where things are and answers with what comes `next`:

| command | what it does |
|---|---|
| `start --looks "..."` | begins with somebody and gives the number. `--from own`: the pictures are yours. `--agent <id>`: that agent makes them (`self`: the one you talk to has a tool for it), with `--style illustration` or `realistic`. |
| `start --id <id>` | pictures for somebody who is here. With `--from` or `--agent`: a whole new set. |
| `add <n> face=a.svg smile=b.svg` | takes pictures in, for `face`, `body`, `scene`, the name of an expression, `photo` (an extra photo) or `none` (put aside): SVG, WebP, PNG or JPEG, all of them or none. The answer has a webp of each to look at and to show. `--face`, `--text` and `--made` as in `resource_register`, once for all or once for each; a face that is no SVG needs `--made`. `--face -`: no square. `--instead <picture>`: a correction that keeps the number. `--suggested`: the places are the agent's idea and count after your yes. |
| `place <n> 3=surprise 5=none` | your yes to the suggested places, with what you changed. `--made`: how all of them were made. |
| `ask <n> [<which>]` | writes the request for the agent that makes the pictures: three faces, or all that is missing. `--like <picture> --change "..."`: one face after that one. |
| `take <n>` | takes in what came of it. `--why` says why something did not: `limit` (with `--wait 4h44m`), `unavailable`, `refused`, `slow`, `failed` or `cancelled` (you do not want to wait). |
| `choose <n> <picture>` | takes this one: a candidate, or an earlier try. Without it the last one counts, and of the candidates none. |
| `skip <n> body` | leaves it out: `body`, `scene`, the names of expressions, or `face` for no pictures at all. `expressions`: those of the three that are not there; the ones that are there stay. |
| `set <n> --person person.json` | the fields and texts of the persona, as `node_create` takes them, checked at once. |
| `show [<n>]` | where one stands, or all of them. |
| `register <n> --actor "..."` | after the last yes: the persona and the pictures that count go into the folder. |
| `remove <n>` | deletes one with its pictures here, after a code. |

- **Until the last yes nothing is in the folder.** Everything lies in `.seogo/local/newface/<n>/`, on this computer only. What was not chosen stays there until you say that it may go; `seogo doctor` says how much it is.
- **`register` makes the same calls that an agent would make**, one after the other (`node_create`, then `resource_register` for each picture), with the rights and the `room_token` of the room, through the running server when there is one. When it stops in the middle, the same command goes on, also when somebody else gives it, and nothing is there twice. A picture that is added later is registered in the same way.
- **The face decides.** What was made after another face does not count any more when you choose a new one, and counts again when you go back. What of it is registered goes into the archive, or comes back, with the next `register`.
- **Limits:** 200 pictures for each, 20 in one command, and no more expressions than a room card has. The drawings are illustrations; for somebody made up who looks like a photo it takes an agent for pictures. Of a real person, whose pictures you give with `--made photo`, nothing is drawn.

<a id="pictures-for-somebody-here"></a>**Pictures for somebody who is here.** "Make pictures for Ben", "expressions for everybody who has none": the same way, with the steps done that are done. The portrait is the chosen face, and only what is missing is made. Nobody asks for a name, and the card stays as it is. Whoever has no portrait gets three candidates first. People who left get none.

- **What goes with the portrait.** One drawn here gets drawings; one of an agent for pictures, as long as this computer knows which one it was, gets pictures of that agent. Beside any other one nothing would be of the same kind, so you are asked: the whole set anew after this portrait, as it is, or more pictures of your own.
- **A real person.** When nobody wrote down how the portrait was made (`made`), you are asked once. For a photo only pictures that you give are taken in, and every command that would draw or make one is refused with the reason.
- **A whole new set** ("make the drawings into real pictures", "a new look for Ben"). The portrait is the reference for the new face. The set that Ben has stays in use until your last yes; then `register` puts the new one in its place and archives the old one.
  To get it back, say so: `seogo newface choose <n> <old face>` and `register`, and the very same files are in use again. Keep the number `<n>` for that. When `register` is broken off, `show` says that there are pictures of both, and the same command goes on.
- **Several people** come one after the other, with the number of pictures said first.

<a id="pictures-of-your-own"></a>**Pictures of your own.** Give one or a whole set at once, in the chat, as paths or as a folder; your files stay as they are. Your agent opens each picture, finds its place, and shows one list with numbers: face, whole body, which expression, scene, an extra photo, or none.
Each has a grade in a word, good, usable or weak, with the reason. You say yes, or "3 is surprise", "leave 5 out", "take 2 as the face". Until then nothing that was there changes. A picture for a place that you name goes there without a grade; you only hear when it is too small for it. The picture that had the place before is put aside and kept.

- **The grade is the agent's view.** seogo measures only the size: a face has at least 512 pixels at the shorter side and 200 for the head, a whole body or a scene 480, an extra photo 320, an expression 160 and 100 for the head. Smaller is called weak and is still taken, and nothing is made larger.
- **What you do not have** is said once and not made beside yours: the plain face stands in for an expression. When you ask for it, you choose: a whole new set in one kind after your picture, as it is, or more pictures of your own.
- **A place that is taken:** the new picture replaces the one before, which goes into the archive. A reference or a photo that somebody registered for something else, like a coat, is never archived.

<a id="pictures-by-another-agent"></a>**Pictures by another agent.** Some agents can make pictures, and the one you talk to can have them make yours: illustrations, or realistic pictures of somebody made up.
This needs a bot that is [connected](clients/orca.md) in a program that starts other agents; which ones it asks is in the adapter of that program. Without one, your agent draws.

- **Who makes them.** What you say comes first ("pictures with ...", "draw them yourself"). Then a tool of the agent itself, then the agent that made pictures on this computer before, then the first of the adapter's list that is installed. Your agent says once who makes them, before the first picture: it counts against your plan with that service, and the description of the looks goes there.
- **What it is told.** seogo writes the request, and the agent hands that file over. It has the looks, the style and the paths of the reference pictures, and nothing about you, your folder's people or your memories. The path itself shows where your folder lies. seogo starts nothing and uses no network.
- **What it can see.** The other agent runs under your account, as all your agents do, and begins in the folder of the bot. The request tells it to use only the files that it names; that is an instruction and no lock.
- **One set is of one kind:** drawn here, or made by one agent. Another kind begins again with the face: one after the chosen picture, or new ones. The pictures from before stay, count no more beside the new face, and count again when you go back to theirs, also after the registration. Pictures of your own go with every kind.
- **When no picture comes at all,** your agent draws the candidates, without a question. It says why, and that another agent can try or the same one later. When only some come, you choose one of them, also when it is the only one, or one of those ways.
- **When no more come after you chose a face,** you hear the cause, and until when a limit lasts if that is known. You can use the person as they are, which is the advice: the plain face stands in for an expression that is missing, and the same agent can make the rest later. Or you begin again: from the chosen picture with another agent, from the start with the same one, or from the start as a drawing.
  What is not possible at that moment is not offered, and nothing is made anew or registered before you answer. What an agent refuses for the same reasons as seogo is neither drawn nor asked for in other words.
- **While pictures are made** you find the name. Everything else waits for them, and nobody is registered with the old one, unless you say that you do not want to wait. Your agent waits three minutes and then stops the other one.
- **What comes back is not trusted.** seogo takes only the files that it asked for, up to 20 MB each, looks at what is in a file and not at its name, makes a webp of it without the notes of its maker, and writes down `made = "generated"`, whatever anybody says. That also takes out the signed mark of some services (C2PA) that a picture was made by AI, which is why `made` is always kept.
- **What this computer remembers** is in `.seogo/local/picture-agent.json`: for each agent when a picture last came, and when and why one did not. No account and no text. Delete it at any time.

<a id="face-and-made"></a>**The face, and how a picture was made.** Two things that `resource_register` and `resource_update` take for a picture:

- `face`: the square that shows the face, `[x, y, side]` in thousandths: `x` and `side` of the width, `y` of the height. The side is at least 50. The small picture in [chats](#faces-above-the-answers) and in the panel is this square. Without it seogo takes the middle of a wide picture and nearly the top of a high one. `[]` takes it away.
- `made`: `"drawn"`, `"generated"` (by a program for pictures) or `"photo"`. A picture from an SVG is `drawn` unless you say otherwise. `seogo pack export` uses it and does not ask again; a photo goes into a pack only when you name it. `""` takes it away.

A file that is replaced loses both.

<a id="the-kind-for-expressions"></a>**Expressions of a persona** ([what for](#expressions)) are of the kind with the name `expression`, `mode = "copy"` and `expression` in its `fields`. New folders have it. In another one an agent offers it (`seogo guide photos`), or you add this:

```toml
[[resources.kinds]]
name = "expression"
mode = "copy"
store = "{_path}/expression/{file}"
owner_types = ["person"]
fields = ["expression"]
local_only = false
```

```json
{"id": "0002", "kind": "expression", "source": "inbox/mira-smile.svg", "fields": {"expression": "smile"}, "text": "Mira smiles"}
```

- **The name** has up to 24 letters of any language, digits and `-`, and begins with a letter or a digit. Capitals make no difference for which one it is.
- **At most 12** for one persona: a thirteenth is refused until one is taken out (`resource_delete`).
- **One of each name.** A new one archives the one before in the same write, and so does `resource_update` when it brings one back or gives it the name of another. When an older seogo or another computer registered a second one, the later one counts, and `seogo check` names the other.
- **The face.** One that is as large as the portrait is cut with the `face` of the portrait. For another size give a `face` of its own.
- For a persona that an agent drew, it changes only the groups `eyes`, `brows` and `mouth` of the SVG, so the face stays the same.

<a id="videos"></a>**Videos.** A registered video has `media` in the answers: `seconds`, `width` and `height`, as the head of the file says (mp4, m4v, mov, webm). What it does not say is left out. seogo
does not play a video and makes no pictures of it.

- **`preview`** is a small picture that others made of a file: a frame of a video, the cover of a document. `resource_register` and `resource_update` take its path in the workspace. For many files it is a pattern,
  `"{dir}/thumbs/{stem}.webp"` (`{dir}`: the folder of the file, `{stem}`: its name without the ending, `{file}`: its name); files without one are named in `without_preview`. `""` takes it away; the picture stays. Answers have
  `preview` with `absolute_path` and `exists`, and `old` when the file is another one than the preview was made of. It is no file of its own in lists and numbers, stays out of git with its file, and goes along when a name changes.
- **What happens in it** is the `description`, with `describe`, `checked` and the rest as for a picture. A list never reads a video for this: it compares the size.
- **Keeping one**: as a photo, one at a time, with `source` and, if there is one, `preview` (from the workspace or `import_roots`). It is copied as it is, up to `max_bytes`, with all that the camera wrote into it
  (`metadata: "kept"`). So the kind needs `local_only = true`. The preview becomes a webp next to it (`<name of the video>.preview.webp`).

```json
{"id": "0001", "kind": "video", "source": "inbox/sea.mp4", "preview": "inbox/sea.jpg", "text": "Ada runs to the water, then she swims", "checked": true}
```

Of a kind with `mode = "copy"`, `replace_with` takes files of up to 64 MiB, and `purge` deletes such; register a bigger one anew, and archive the old one. An agent shows a video as its preview and a link: chat programs show no video in `![]()`.

A script that has to know of new photos is a hook of this computer: [`on_change`](#local-config) gets their number, kind and path under `resources`.

**In git or not.** A few portraits and references are small and belong in git (`local_only = false`). Thousands of photos do not
(`local_only = true`): git keeps every version for ever, and every clone gets them all. What keeps them out is a rule for their folder in
`.seogo/setup.toml`; a rule on the folder is one line in `.gitignore`, a rule on the `kind` is one for each photo
and has to be applied again after new ones. Give a rule only for a folder that holds nothing else: everything in it stays out of git.

```toml
[[resources.tracking]]
path = "media/photos/**"
store = "exclude"
```

With `local_only = false` the next `seogo commit` takes registered files that git does not have yet, in commits of their own: at most 500 files and
256 MB each, and none is begun after five minutes (`left`; the next run goes on). `registered` in its answer has their number, kinds, size and the first
five names. It leaves out a file that is not the one that was registered any more, one that somebody staged, one that is excluded from git, and one that `[commit] paths` does not list. The name of a file with secrets (`.env`, `*.key`, `*token*` and the
others that `file_read` refuses) keeps any registered file out, also a copied one, until a person adds it with `git add`.
`--dry-run` tells what would be taken by the size of the files, without reading them.

When a line of the registry is broken, or the registry was there and is gone, `seogo commit` commits nothing and says why: seogo could not tell which
files are to stay out of git. This holds only in a folder that has a kind with `local_only = true`, and not in one that never had a registry.

To take one out of git again, archive its registration (`resource_delete`) or list it in `.gitignore`. After `git rm --cached` alone it is left out only until
that is committed; then it is a registered file that git does not have.

Files that are not in git do not come to other computers and are in no backup of the repository: use the [mirror](#seogosetuptoml)
or a backup of your own. The mirror folder can be on another drive or a network share. A file that git has already stays there until
a person takes it out with `git rm --cached`, and older commits keep it.

An agent takes you through all of this one question at a time: ask it to sort the pictures, or read the steps with
`seogo guide photos`.

When two computers each chose a file of a `single` kind and are then merged, the one chosen last counts, and at the same time the
one with the greater id. The others count as archived; `seogo check` names them until `resource_delete` writes it down.

```toml
[[resources.kinds]]
name = "portrait"
mode = "copy"
store = "{_path}/portrait/{file}"
owner_types = ["person"]
single = true
local_only = false

[[resources.kinds]]
name = "photo"
owner_types = ["person"]
local_only = true
fields = ["scene", "fullbody", "best"]
owner_fields = ["name", "team"]
```

### `[wiki]`

| key | type | default | meaning |
|---|---|---|---|
| `pages` | glob or list | required | Wiki pages. |
| `page_dir` | string | none | Folder for new pages (`<slug>.md`). None: pages cannot be created. |
| `raw_dir` | string | none | Folder for ingested raw sources. None: ingest is disabled. |
| `index` | string | none | Generated index page. A file there that seogo did not make stays as it is, and `seogo check` says so. |
| `log` | string | none | Append-only log page. seogo adds a line per write: `- 2026-01-02 08:19 update [Title](path) (who)`. It is for people, and its form can change: programs read the audit log. After a `seogo sync` the lines need not be in order of time. |
| `read_only` | bool | `true` | Wiki writes need `false` here and `[write] enabled = true`. |
| `stale_days` | integer | `365` | Pages older than this (frontmatter `updated`, else file time) are reported as stale. |
| `node_type` | string | `"page"` | Type name of page nodes. |
| `roots` | array of strings | `[]` | Entry pages, never reported as orphans. |
| `lint_unsourced` | bool | `true` | Report lines with numbers but no link or footnote. |
| `areas` | array of tables | `[]` | Per-folder rules, below. |

#### `[[wiki.areas]]`

An area gives the pages under one folder their own rules. The `[wiki]` keys
above stay the defaults, so a config without areas works as before.

| key | type | default | meaning |
|---|---|---|---|
| `path` | string | required | Workspace-relative folder, e.g. `"decisions"` or `"wiki/business"` (no leading or trailing `/`, no `.`, `..` or glob). |
| `read_only` | bool | `[wiki] read_only` | Wiki tools refuse to create, update or archive pages here. |
| `page_dir` | string | the area's `path` | Folder for pages created with `wiki_page_create` `area = "<path>"`. Must be inside `path`. |
| `lint_unsourced` | bool | `[wiki] lint_unsourced` | Unsourced-number check for pages here. |
| `stale_days` | integer | `[wiki] stale_days` | Stale threshold for pages here. |

`seogo check` (also `workspace_check`) warns when a folder named in `[wiki]
pages`, `page_dir`, `raw_dir` or an area's `path` or `page_dir` does not exist.
It is a typo or a folder that was moved, or it is simply not there yet: the
first page or source seogo puts there creates it. It is never an error.

Precedence: a path follows the area with the longest `path` that contains it
(whole folder names: `wiki/bus` does not contain `wiki/business/x.md`); keys
that area leaves out come from `[wiki]`; a path in no area follows `[wiki]`.
Areas are rules over paths, not page lists: a page still has to match
`[wiki] pages`. A new page's path is checked the same way, so `dir` can lead
into a nested area and that area's `read_only` applies. Ingested raw files
follow the area of `raw_dir` (usually none, so `[wiki] read_only`). The wiki
write tools are listed when `[write] enabled = true` and `[wiki]` or any area
is writable. `[write] protected` still blocks every seogo write, wiki or not.

```toml
[wiki]
pages = ["decisions/[0-9]*.md", "wiki/**/*.md"]
page_dir = "wiki"
raw_dir = "wiki-raw"
index = "wiki/INDEX.md"
log = "wiki/LOG.md"
read_only = false
stale_days = 365
lint_unsourced = true

# owner decisions: readable as wiki pages, never written by wiki tools
[[wiki.areas]]
path = "decisions"
read_only = true

# moved business reviews: older and mostly unsourced figures
[[wiki.areas]]
path = "wiki/business"
lint_unsourced = false
stale_days = 730
```

Page writes (see [DESIGN.md section 5](DESIGN.md#5-wiki-layer)):
`wiki_page_create` takes `area` (an area's path, else `[wiki] page_dir`), `dir`
(a subfolder under that page_dir) and `frontmatter` (extra keys: strings,
numbers, booleans or lists of those; `title` and `updated` are set by seogo).
`wiki_page_update` takes `expect_sha` (the `sha256` from `wiki_page_get`),
`body_only` (keep the front matter) and `refresh_updated` (default `true`:
front matter `updated` becomes today). A page has one H1: `wiki_page_create`
adds `# <title>` only when the body does not start with an H1, and a
`body_only` body without an H1 keeps the page's current one.
`wiki_page_move` moves a page to `dir` (under the page_dir) or `area`,
keeping its file name unless `slug` is given; it takes `expect_sha`,
refuses read-only areas, rewrites the wiki and Markdown links that reach
the page (and the moved page's own relative links), regenerates the index
and logs `move ... from <old path> (by <actor>, room <room>)`.

### `[files]`

Folders whose files agents may find with `file_find` and read by path with `file_read`. Without it the
tools are not listed.

| key | type | default | meaning |
|---|---|---|---|
| `roots` | array of folders | `[]` | Open folders, relative to the workspace, e.g. `["docs", "wiki"]`. No glob, not the workspace itself. A root may lie in a folder that `settings.exclude` names; below a root those names stay closed. |
| `exclude` | array of folders | `[]` | Folders inside the roots that stay closed. |
| `max_file_mb` | 1 to 16 | `2` | `file_find` does not look into larger files; it names them in `skipped`. |

`seogo check` warns about a root that does not exist or is a link, and about an `exclude` that closes nothing, e.g.
because its name is not written correctly.

Never read or shown, whatever the settings say, because of their name (upper and lower case are the same; a copy like
`server.key.bak` counts as the file):

- links; folders and files named `.git`, `.seogo`, `.ssh`, `.aws`, `.gnupg`, `.kube`, `secrets`, `.secrets` or `credentials`;
- `.env*`, `*.env`, `*.tfstate`, `rooms.toml`, `.docker/config.json`, and what holds logins: `.npmrc`, `.pypirc`, `.netrc`,
  `.pgpass`, `.htpasswd`, `.git-credentials`;
- key files: `*.pem`, `*.key`, `*.pfx`, `*.p12`, `*.p8`, `*.ppk`, `*.jks`, `*.keystore`, `*.kdbx`, `*.asc`, `id_rsa*` and the like;
- files with `token`, `credential`, `secret`, `password` or `service-account` anywhere in their name, unless they are
  documents (`.md`, `.rst`, `.adoc`, `.html`). This also closes a harmless `tokenizer.json`; give it another name to open it.

Where writes are [answered first](write-guarantees.md#writes-that-are-answered-first), a file is shown with those that are not
in it yet and has `unsaved: true`.

A name is no proof: a key in a file with another name is open, so do not open a folder that holds keys. Texts over
16 MiB are not read. One answer holds at most 1 MiB, also with `max_bytes: 0`; the rest comes with `next`.

### `[server]`

| key | type | default | meaning |
|---|---|---|---|
| `port` | integer | `47821` | HTTP port on `127.0.0.1` (`seogo serve --http --port` overrides). |
| `token_file` | string | this workspace's own file | Server token file, created on first use (`seogo token`, `seogo serve --http`), outside the workspace. The default is `<config dir>/workspaces/<folder>-<hash>.token`, one per workspace folder, so two workspaces never share a token; the config dir is `$SEOGO_CONFIG_DIR`, else `%APPDATA%/seogo` on Windows, else `$XDG_CONFIG_HOME/seogo` or `~/.config/seogo`. Variables in a value you set are expanded. A path inside the workspace is refused when the config loads. Only a missing file is created; a file that cannot be read or does not hold one line of 16 to 256 letters, digits, `-` or `_` is an error and is left as it is. Use the token seogo makes (random, 192 bits): any program on this computer may ask the server for a proof that it knows the token and try guesses against it, so a token made up by a person can be found. |

### `[commit]`

| key | type | default | meaning |
|---|---|---|---|
| `paths` | array of globs | `[]` (any) | Paths `seogo commit` may commit. It only ever commits files seogo itself changed (from the audit log) and the [export folder](DESIGN.md#sqlite-and-git-the-export-folder) of a sqlite memory store, which it takes even when this list leaves it out; to keep memory out of git, ignore that folder in `.gitignore`. Registered files of a kind with [`local_only = false`](#resources) are taken when this list has them. It also takes `seogo.toml` when [`workspace_keeper`](#the-keeper) changed it and nobody else did. |
| `trailer` | array of strings | `[]` | Lines appended to the commit message (e.g. co-author trailers). |
| `schedule` | table | none | Daily commit run by the HTTP server (below). |

`[commit.schedule]`:

| key | type | default | meaning |
|---|---|---|---|
| `enabled` | bool | `false` | Turn the daily commit on. A running server notices the change within a minute (0.3.1 and older: after a restart). |
| `at` | string | required | Local time `HH:MM`. |
| `utc_offset_hours` | integer | `settings.utc_offset_hours` | Time zone of `at`. |
| `window_minutes` | integer | `120` | A run missed by more than this (server was down) is skipped. |

### Filters

Used by `where`, `scope`, `when`, `member_where`, `from_where`, `to_where` (and by the query
tools). Several operators in one table are combined with AND.

```toml
{ field = "status", eq = "active" }      { field = "status", ne = "left" }
{ field = "team", in = ["01", "02"] }    { field = "id", matches = "^0[1-8]$" }
{ field = "advisor", exists = true }     { field = "tags", contains = "x" }
{ all = [ ... ] }   { any = [ ... ] }   { not = { ... } }
```

Short form: `{ status = "active", team = ["01", "02"] }` (every key must hold; a list means `in`).

### Templates

Labels, folder names, `item_heading`, check templates and similar strings replace `{field}`
with the node's field value (missing fields become empty). `{map.NAME[field]}` looks the field
value up in `[maps.NAME]`.

---

## .seogo/setup.toml

Committed with the workspace; holds no secrets and no absolute paths. `seogo doctor` checks a
computer against it (and never changes anything); `seogo setup` shows the plan and `seogo setup
--apply` carries it out after confirmation. At a terminal both say in words what they do; without one, or with `--json`, the answer is JSON
with the text of every change. `seogo init` writes a first one. Without this file `doctor` only checks the
workspace.

Trust: the commands in this file (`clients`, `schedule`) come from the repository, so
`seogo doctor` and the `seogo setup` plan never run them. The plan lists every command;
`seogo setup --apply` runs them only after you confirm on the terminal (or pass `--yes`). An agent
that sets up a computer in a chat has no terminal and must not use `--yes`: it shows the plan, and after the person agreed it runs
`seogo setup --apply --plan <code>` with the `plan` code of the answer. If the plan is another one by now
(a command, or what seogo would write into a file), nothing runs and the new plan comes back. A script that a command
starts is not part of the code: seogo sees the command, not what the script does. The code proves that the plan is the one shown, not that a person agreed. Read
the commands before you confirm, especially after cloning a workspace you did not write. What
`--apply` set up is recorded in `.seogo/local/setup-state.json` (per computer, keyed by the exact
commands); a changed command shows up as a new step, and `seogo setup --recheck` checks
recorded steps again.

| key | type | default | meaning |
|---|---|---|---|
| `schema_version` | integer | none | Format version; newer than this build (`1`) is refused. |
| `min_seogo` | string | none | Oldest seogo version that works (`"0.1.0"`). An older one names this version and how to upgrade when it cannot read the settings, in `seogo doctor` and in `seogo setup`. Raise it together with a setting that needs it ([mixed versions](compatibility.md#mixed-versions)). |
| `server` | table | see below | Port and autostart. |
| `rooms` | array of strings | `[]` | Rooms that need a token on every computer; each must be in `[[permissions.rooms]]`. |
| `clients` | array of tables | `[]` | Client registrations (below). |
| `schedule` | table | none | Daily `seogo commit` (below). |
| `resources` | table | see below | Storage rules for heavy files and the mirror. |
| `agents` | table | none | Keep the seogo sections of the agent instructions file current: `file` (workspace-relative, default `"AGENTS.md"`). `seogo setup` adds missing sections and replaces unedited old ones; edited sections are only shown as a diff. See [agents-md.md](agents-md.md). |

`[server]`:

| key | type | default | meaning |
|---|---|---|---|
| `port` | integer | none | Must equal `[server] port` of `seogo.toml` when set. |
| `autostart` | bool | `false` | Start the HTTP server at login, and with `seogo setup --apply` at once when none runs. Always for the current user, without administrator rights, and what is there with the name is kept ([how](#the-server-at-login)). |

<a id="the-server-at-login"></a>With `autostart`, `seogo setup --apply` registers one entry for this folder (`seogo-<folder>-<hash>`), after the plan showed it:

- **Windows**: a task of the Task Scheduler, without a console window. (A task registered by 0.1.0 opens one; remove it and run setup again.)
- **Linux**: a systemd unit of this user in `~/.config/systemd/user/`, with the folder settings the terminal has (`SEOGO_CONFIG_DIR`,
  `SEOGO_STATE_DIR`, `SEOGO_LOG_DIR`, `XDG_CONFIG_HOME`, `XDG_STATE_HOME`). It runs while you are logged in; `loginctl enable-linger` keeps it
  running without a login, and is for you to decide. Where systemd does not answer for the user (a container, some WSL), setup says so: run
  `seogo serve --http` in a window of its own.
- **macOS**: a launch agent in `~/Library/LaunchAgents/`. **Not tested.**

Before it registers anything, setup looks whether another program has the port. The port is the same on every computer of the folder, so seogo does
not change it by itself. A large folder may need minutes until its server answers; setup then says that it still reads, and `seogo status` says
when it is done. If it ended, setup and `seogo doctor` say why. `seogo service install` and `uninstall` print the same as commands to run by hand.

<a id="other-pcs"></a>**Other computers.** `seogo sync` writes `.seogo/pcs/<number>.toml` for the computer it runs on, commits it on its own and sends it along:

```toml
format = "seogo-pc/1"
name = "study"          # only when you gave one: seogo setup --pc-name "study"
seogo = "0.5.0"
since = "2026-12-28"    # the day it sent something with this version for the first time
```

- `seogo doctor` lists the others (`other PCs`) and warns about one below `min_seogo`. Look there before you add a setting older versions do not know.
- The list is not complete: computers with 0.4.0 or older write no file, nor do those that never send anything with `seogo sync`. While an older
  server still runs for the folder, its version is written.
- The number is random and another one in every folder and clone, so nobody can tell that two folders are on one computer. It is kept in
  `.seogo/local/pc.json`; a folder that is moved on this computer keeps it, and a copy, here or on another computer, gets a new one (it compares a random value in the config folder, `pc-id`, that is never committed; without it this computer counts as a new one). **In a public repository everybody can read these files.**
- When a computer was cloned with its config folder and the workspace, both have one number and their sync can stop at a conflict in that file: delete `pc-id` in the config
  folder (`<config dir>`, see [Local config](#local-config)) on one of them, and it gets a new number.
- For a computer that is gone, delete its file and commit that. To have no files at all, let git ignore `.seogo/pcs/`.

`[[clients]]`: seogo knows no client by name; everything is argv lists (see `adapters/`).

| key | type | default | meaning |
|---|---|---|---|
| `name` | string | required | Name shown by `doctor` and `setup`. |
| `check` | array of strings | required, not empty | Exits 0 when the client is already set up. |
| `register` | array of strings | required, not empty | Sets it up. |
| `optional` | bool | `false` | A computer without this program is fine. |

Placeholders in argv: `{exe}` (this seogo), `{workspace}`, `{name}` (workspace folder name),
`{port}`, `{time}` (`schedule.commit_at`) and `{url}` (server URL with the token; filled in only
when the command runs and never printed). Commands run in the workspace with a 60 s limit.

`[schedule]`:

| key | type | default | meaning |
|---|---|---|---|
| `commit_at` | string | required | Local time `HH:MM`. |
| `runner` | string | `"server"` | `server` (the HTTP server's `[commit.schedule]`, which must be enabled with the same `at`), `os` (the OS task scheduler; on Windows the task `seogo-commit-<folder>-<hash>`, before 0.4.0 without the hash) or `command` (`check`/`register` argv). |
| `check` | array of strings | `[]` | `runner = "command"` only (then required). |
| `register` | array of strings | `[]` | `runner = "command"` only (then required). |

`[[resources.tracking]]`: the first matching rule decides how a file is stored; a file no rule
matches stays in git. A rule matches when all of its given conditions hold, and must give at
least one of `kind`, `ext`, `path`, `min_size`.

| key | type | default | meaning |
|---|---|---|---|
| `kind` | string | none | Registered resources of this kind. |
| `ext` | array of strings | `[]` | File extensions, without the dot, any case. |
| `path` | glob | none | Workspace-relative glob with `/` (no leading `/`, no `..`), e.g. `"media/photos/**"`. |
| `min_size` | string | none | Files at least this large: `"20MB"`, `"512KB"`, `"1GB"` or bytes. |
| `store` | string | required | `git`, `lfs` or `exclude`. |

The rules become a managed block in `.gitignore` and `.gitattributes` (lines outside the block
are never touched); `seogo setup --apply` and `seogo sync` keep it current.

Git patterns cannot say "larger than" or "registered as kind X", so a rule with `kind` or
`min_size` is written as a list of files, between `# seogo files of rule <id>` and
`# seogo end of files`. The list is the same on every computer: a file another computer listed stays listed
while it is missing on this computer (excluded files do not travel through git). It leaves the list
when it is present here and no longer matches, or when the rule changes (a new id). A file
deleted on every computer keeps its line until the rule changes; the line is harmless. A file that
grows past `min_size` on a computer that does not run `seogo sync` or `seogo setup --apply` is not
ignored yet; `seogo doctor` reports excluded files that are committed.

`[resources.mirror]`:

| key | type | default | meaning |
|---|---|---|---|
| `enabled` | bool | `false` | `seogo mirror` and `seogo sync` copy excluded files to and from the per-computer mirror folder (local config `[mirror] path`). Never deletes or overwrites. [Private memory](#private-memory) is not copied unless `seogo mirror --private yes` allows it on this computer. Files with the same size and time (up to 2 seconds apart), and those that were the same when they were last compared, are not read again; `seogo mirror --compare` reads all of them. Two that differ are named (`differ`) in every run until one of them changes. A file that is open elsewhere or changes while it is copied is left for the next run (`left`, `left_count`, `error`), and the others go on; `seogo sync` then ends with exit code 1, and `seogo doctor` and `seogo summary` say so. |

### `seogo doctor` in plain words, and what it can fix

`seogo doctor` answers with JSON. `--format text` says the same in sentences, in the language of `--lang` or `SEOGO_LANG`, else in that of the folder: what can be fixed, what a person should
look at with the next step, and how much is good. An item has a `code` that stays the same when its text changes.

`seogo doctor --fix` shows what it can do, asks, and does it. It never deletes, never pushes, and runs none of the commands in `setup.toml`. Doing it again changes
nothing. In this order:

| `code` | what it does |
|---|---|
| `uncommitted` | commits what seogo changed, when something of it has waited for a day or longer: the files it shows, and no others. Files that were only registered wait for the next `seogo commit` |
| `git_files` | brings seogo's lines in `.gitignore` and `.gitattributes` up to date, and commits that |
| `server_token`, `room_token` | makes a token that is missing on this computer; its value is not shown |
| `pending_memory` | saves memory entries that wait on this computer |
| `autostart` | the start of the server at login, as `seogo setup --apply` does; the commands are shown. Also when it was set up once and somebody deleted it |
| `server_off` | starts the server that is set up to start at login and does not run |

For an agent: without a terminal `--fix` only shows, with a code. After the person agreed, `seogo doctor --fix --plan <code>` does exactly that; when something
changed since, it does nothing and shows the new list.

---

## Local config

Per-computer settings that must never come from the repository. The file is

```
<config dir>/workspaces/<workspace folder name>-<hash>.toml
```

where `<config dir>` is `$SEOGO_CONFIG_DIR`, else `%APPDATA%/seogo` (on systems without
`APPDATA`: `$XDG_CONFIG_HOME/seogo`, else `~/.config/seogo`), and the hash identifies the
workspace folder. `seogo check` prints the exact path as `local_config`. A missing file is an
empty config; an invalid one is a `check` error.

| key | type | default | meaning |
|---|---|---|---|
| `schema_version` | integer | none | Format version; newer than this build (`1`) is refused. |
| `hooks` | table | empty | Commands run by the HTTP server (below). |
| `mirror` | table | none | Mirror folder (below). |
| `idle` | table | none | Background work and the file watcher of a server (below). |
| `requests` | table | none | Request numbers (below). |
| `accept` | table | none | Whether the HTTP server answers writes before they are in the files (below). |

`[hooks]` (argv lists, run in the workspace folder, in the background):

| key | type | default | meaning |
|---|---|---|---|
| `on_commit` | array of strings | `[]` | After a scheduled commit; the result JSON is in `SEOGO_COMMIT_RESULT`. |
| `on_change` | array of strings | `[]` | After every successful write tool; a summary JSON is in `SEOGO_CHANGE`. After `resource_register` it has `resources`: `id`, `kind` and `path` of each new file, but not those of a whole folder. Also for writes that `seogo call` and `seogo memory add` hand to the server; without a server, or with `--direct`, they run no hooks. |
| `on_conflict` | array of strings | `[]` | When an [answered write](write-guarantees.md#writes-that-are-answered-first) was kept aside because someone else changed the same lines; a summary JSON (`op`, `tool`, `room`, `actor`, `at`, `files`) is in `SEOGO_CONFLICT`. An older seogo refuses a local config that has it. |

`[mirror]`:

| key | type | default | meaning |
|---|---|---|---|
| `path` | string | none | Folder (e.g. a network share) that excluded files are mirrored to. Variables are expanded. |

`[idle]`: when a server does background work (see [Background work](#background-work-and-the-file-watcher)):

| key | type | default | meaning |
|---|---|---|---|
| `watch` | bool | `true` | Watch the source folders and apply outside changes in the background. `false`: check every source on every call, as earlier versions did. |
| `quiet_ms` | integer | `2000` | Run waiting work after this many milliseconds without a call. |
| `max_delay_ms` | integer | `30000` | Run waiting work at the latest this many milliseconds after it arrived, even when calls keep coming. |
| `full_check_minutes` | integer | `10` | Run every job once this often while idle (for the watcher: check every source, in case an event was missed). |

`[requests]`:

| key | type | default | meaning |
|---|---|---|---|
| `keep_days` | integer | `7` | Days a `request_id` is remembered on this computer (see [write-guarantees.md](write-guarantees.md#one-write-per-request-number)). |

`[accept]` (see [write-guarantees.md](write-guarantees.md#writes-that-are-answered-first)). A seogo older than this setting refuses a
local config that has it: before [going back](compatibility.md#going-back-from-040-to-031) run `seogo flush --stop`, settle the conflicts and remove the table.
`seogo setup --answer-first` changes `mode` without an editor ([below](#answering-first)).

| key | type | default | meaning |
|---|---|---|---|
| `mode` | string | `"sync"` | `sync`: the answer comes when the files are written. `async`: the HTTP server may answer when the write is in the accept log, and put it into the files later. |
| `dir` | string | the state folder | Folder of the accept log: an absolute path outside the workspace, on a fast disk (`seogo doctor` measures it). Variables are expanded. A new folder is used once nothing waits in the old one. |
| `quiet_minutes` | integer | `10` | Save after this many minutes without a call. |
| `max_delay_minutes` | integer | `30` | Save at the latest this many minutes after the oldest waiting write, even when calls keep coming. |

---

## Background work and the file watcher

A server (`seogo serve`, stdio or HTTP) keeps work that can wait out of the request path. One
idle scheduler per workspace runs it on its own thread, one job after another: when a job has
work waiting and no call has run for `quiet_ms`, or at the latest `max_delay_ms` after the work
arrived, and once every `full_check_minutes` while idle. The settings are per computer (`[idle]` in
the local config above, or `SEOGO_IDLE_QUIET_MS`, `SEOGO_IDLE_MAX_DELAY_MS` and `SEOGO_WATCH=off`
in the environment, which win); nothing about it is in the workspace, so a clone behaves the same
on every computer. Why these defaults: 2 s lets a burst of writes (a sync, a batch job) finish before
the reload starts; 30 s is under the time-outs of common MCP clients and still batches a burst;
10 min bounds how long a missed event can go unnoticed.

The first job is the file watcher. Before it, every call checked the path, mtime and size of every
source file and reloaded the graph when one had changed, and the call waited for both: on a slow
or busy disk that was seconds per call, and one long reload made every call in every room wait.
Now:

- The watcher (inotify on Linux, FSEvents on macOS, ReadDirectoryChangesW on Windows) watches the
  folders the sources live in: the base folder of every glob (recursively), the folder of every
  single source file (records, event logs, sections, bundle documents, the resource registry, the
  config). Changes under `.git`, `.seogo/local`, `.locks` and media files (images, video, audio,
  archives) are ignored.
- **Reads answer at once from the loaded snapshot.** Changed paths are collected; the scheduler
  applies them by the same check and reload as before, on its thread. When the reload is done the
  new snapshot replaces the old one in one step. Reads never wait for it.
- **Freshness changes.** A read may answer from a snapshot that does not have a change made
  outside seogo yet: for up to `quiet_ms` after calls stop, at most `max_delay_ms` while calls keep
  coming, plus the time the reload takes. Such an answer says so: a JSON answer gets
  `"snapshot_stale": true`, `"pending_changes"` (paths seen; some may turn out to change nothing)
  and `"snapshot_loaded_at"`; a text answer (a bundle) ends with
  `<!-- seogo: snapshot_stale pending_changes=N snapshot_loaded_at=... -->`.
- **Reads go on when the files cannot be loaded.** A file that `seogo.toml` names is not there, `seogo.toml` itself is missing or
  has a mistake: a server that had loaded the workspace before answers reads from that, with the writes it answered since, and
  every such answer has `"snapshot_stale": true` and `"snapshot_error"`, which names the file and where it is named (a text has `snapshot_error=...` in
  its last line). Writes and `workspace_check` are refused with the code `unreadable` until it is put right; the next change of
  the file or of `seogo.toml` loads the workspace again. seogo also tries again by itself, after 3 seconds and then less often, up to once a
  minute (on a slow disk at most half of the time): nothing reports that another program let go of a file. A file that is away for a moment, because somebody puts a new one in its place, is looked for again for half a second first.
- **A lookup that finds nothing looks again.** `not_found` while changes wait may only mean that
  the file is new. The server then applies the waiting changes at once (reason `lookup` in the
  call log), waits for them at most 5 s and repeats the lookup. If they still wait after that, the
  `not_found` error carries `snapshot_stale`, `pending_changes` and `snapshot_loaded_at`, and its
  hint says to retry. Other reads never wait.
- **Only what was reported is checked.** An apply looks at the reported paths and takes everything
  else from the last reload. A report about a folder, or about something that is gone, counts for
  everything below it. When a report cannot be matched with what was read (a folder reached through
  a link, a short 8.3 name), and after a changed config or a write that failed midway, the apply
  checks every source. The call log says which it was (`checked`: `paths` or `all`).
- **A reload reads only changed files.** The texts of the source files stay in memory; a file is
  read again when its mtime or size changed (or it changed in the last 2 s). `max_delay_ms`
  bounds when a reload starts, not how long it takes.
- **Normal priority on Windows.** The Task Scheduler starts tasks at low CPU, disk and memory
  priority, and a low-priority program hardly runs while others keep the computer busy: a reload of a
  second can take minutes. `seogow` (which the tasks start) and
  `seogo serve` set themselves back to normal at start
  (`SEOGO_PRIORITY=inherit` keeps what it was started with).
- **Writes do not wait for a reload.** A write tool reads only the files it changes, checks the
  result in memory before it writes, and puts it in place for the next read. A server ends a write
  that cannot start within 5 s with `not_accepted`; it is never written later
  ([write-guarantees.md](write-guarantees.md)). The files are read again once in the background.
- **`workspace_check` sees the files as they are.** It checks every source first and waits for a
  reload when one is needed.
- **Safety nets.** An overflowing event queue, a watch error, a watched folder that is removed or
  replaced, or a config change that moves source folders leads to a full check and a new watch.
  Every `full_check_minutes` a full check runs anyway: while idle, or as the next apply when
  changes keep coming. Where no watch can be set up
  (some network drives) the server falls back to checking every source on every call, and tries
  to watch again every `full_check_minutes`.
- Limits: a change the operating system does not report (some network file systems, the target of
  a link inside a source folder) is seen by the periodic full check at the latest. The CLI (`seogo get`, `seogo query`, and `seogo call`
  without a server) has no watcher: it checks the files on every run, as before.
- The call log records every apply (`"event": "apply"`, reason `idle`, `max_delay`, `lookup` or
  `periodic`, the number of changes, whether it reloaded, `checked`, `paths_looked_at`, `files_read`, and its steps), and the
  `pending_changes` of every call answered while changes waited. `GET /health/<token>` and
  `seogo doctor` show the watcher: watching or checking every call (and why), changes waiting,
  the last apply, overflows and errors. `seogo doctor` warns when a reload took 30 s or more,
  when a change has waited 60 s, and when the server runs at low priority.

Other background jobs implement the same `IdleJob` trait (`waiting`, `run`, `tick`) and register
with the workspace's scheduler (`Workspace::scheduler`), so they share these settings and run only
when the server is idle. The second job is `memory_sync`: with the sqlite memory backend and
`memory.sqlite_sync = "idle"` (the default) it writes the memory changes a server holds in memory
to the database file (see [DESIGN.md 2.9](DESIGN.md#29-memory-store-and-backends)). Its runs are
in the call log as `"event": "apply"` with `"job": "memory_sync"`, the number of changes written,
`ms`, `conflicts` and its steps.

---

## Connections

`seogo setup --connect <client>=<name>` lets an agent program on this computer answer from this workspace. The clients it knows are
part of seogo ([`adapters/`](../adapters/README.md)); that is only Orca, where `<name>` is a bot: `--connect "orca=helper"`.

| option | meaning |
|---|---|
| `--connect <client>=<name>` | Give this one the tools of the workspace and a section in its instructions. `none`: no connection. Takes back what an earlier one wrote, and `seogo setup` does not ask again. |
| `--home-room <room>` | The room its main chat belongs to, by name or id. Needed only when the workspace has several rooms. |
| `--lang en\|ko` | The language of the section and of what the command says. Default: the one of the connection from before, `SEOGO_LANG`, else the one the rooms of the folder are written in. |
| `--own-text` | Its instructions say it in your own words. seogo registers the tools and writes no section. |
| `--open-chat <room>` | Open a chat with the name of this room (named here by its name or number) as its title. Nothing is opened when the room is the one of the main chat, when a chat with the title is open, or when one has nearly the same title (then the plan names it). Its agent greets the user once. |
| `--open-chats` | The same for every room that has no chat, one after another. The plan starts with their number: **in each chat the agent answers once**, and that is usage. It stops at the first that fails; the same command again goes on and leaves out what is open. Rooms that ended are left out. |
| `--tell-chats <number>` | After a [changed name](#changing-a-name): tell the open chats of its rooms to prepare the room again. The number is `id` in the answer of `node_rename`. **In each the agent answers once.** Whoever was told is noted, so the same command again goes only to those it missed. |
| `--nightly commit\|push\|off` | A daily job of the client: `seogo commit`, with `push` also `seogo sync --push --yes`, then the text of `seogo summary` in its main chat. **`push` sends every commit of this branch that is not on the remote yet, also those people made**, every day without asking again. Refused while `[commit.schedule]` or `[schedule]` commits the folder already, or the job of another connection does. A job that somebody edited is neither changed nor removed. |
| `--nightly-at HH:MM` | When it runs, by the clock of the client. Default `23:30`. |
| `--weekly on\|off` | A weekly job of the client that says in its main chat [what somebody should look at](clients/scheduling.md#once-a-week-what-somebody-should-look-at). In a week with nothing no agent is started, so it uses nothing. There is none unless you ask for it. |
| `--weekly-at "mon 09:00"` | The day (`mon` to `sun`) and the time, by the clock of the client; goes with `--weekly on`. Default `mon 09:00`. |
| `--compact-hook on\|off` | Two hooks in the Claude settings of a bot that runs Claude Code, which say [what a summary of a long chat should keep](#when-a-long-chat-is-compacted). **They are on by themselves**, for connections from before with the next `seogo setup --apply`: the plan shows the file and the lines. `off` takes them out, and they stay out until `on`. |

With one connection the other options work without `--connect`. The client asks the server for its tools: where the folder does not start the server at login
(`autostart = false`), start it with `seogo serve --http` before `--connect`. Without it nothing is registered and no chat is opened, and the plan says so.

### Answering first

For a computer whose disk is often slow or busy: the HTTP server answers a write when it is safely in a log on this computer, and puts it into the files later
([what that means](write-guarantees.md#writes-that-are-answered-first)).

| command | meaning |
|---|---|
| `seogo setup --answer-first on` | Only shows what it means, and the code of the plan. |
| `seogo setup --apply --answer-first on` | Writes `[accept] mode = "async"` into the [local config](#local-config) of this computer after a yes; all else in that file stays. It begins when the HTTP server is started again. |
| `seogo setup --apply --answer-first off` | The default again: writes `mode = "sync"`, saves what waits (like `seogo flush --stop`), and a server that runs answers from then on when the files are written, without a restart. When something cannot be saved, the step has failed and `seogo flush --stop` says what is left. |

Alone it does only this, and the folder needs no `.seogo/setup.toml` for it. `seogo doctor` says how many answered writes wait and how fast the log is. To see the files of what was answered now, run `seogo flush`.

### <a id="receiving-from-other-pcs"></a>Receiving from other computers

With Orca, we recommend one computer with the bot, the folder and seogo, from which the bot starts work on the others: [several computers](clients/orca.md#several-computers).
What follows is for one repository on several computers, when none of them can stay on or you must work offline.

| command | meaning |
|---|---|
| `seogo setup --apply --receive 30` | Every 30 minutes (5 to 1440) the HTTP server of this folder looks whether other computers pushed something, and puts it into the folder. Shows what it means and asks, like the rest of `seogo setup --apply`; without `--apply` it only shows it. Alone it does only this. |
| `seogo setup --apply --receive off` | It does not (the default). |
| `seogo sync --receive` | Once, now, by the same rules. |

The choice is kept on this computer, in `workspaces/<folder>-<hash>.receive.toml` of the config folder, so a `git pull` cannot turn it on.

- **It asks nothing.** Rules, rooms and settings that other computers push come in too. What is in `[server]` counts after the server is started again; the answer and the summary say so.
- **It does not push.** What is written on this computer gets to the others with `seogo sync --push`, by hand or by a [daily job](clients/scheduling.md).
- **It needs a running HTTP server**, and waits while somebody writes or calls tools (two minutes of quiet; after a day it does it anyway).
- **It takes nothing from a person.** Nothing is received, and nothing is changed, when there is: a commit of a person that is not pushed (it would get another id; push it, or run `seogo sync`); a
  change of a tracked file that seogo did not write, staged or not; a new file where one of the others would go; a merge or rebase in progress; `commit.gpgsign` with commits that would have to be
  signed again; a conflict; an error that `seogo check` did not find before; a file that a program has open; a server of another version, or an update that runs. The reason is in `seogo doctor` and in the summary until it is gone.
  `seogo doctor` also warns when no server runs, or when it has not looked for three times as long as it should.
- **What somebody took out of the remote does not come back.** When commits that this folder has were on the remote and are gone there (`git push --force`, maybe because of a password in one of them),
  neither `seogo sync` nor `--receive` puts them on top of the new ones, also after a `git fetch`. The message says how to look at them, and the command for either decision.
- **It needs free space in the state folder of this computer** for a copy of all files that git has, plus 500 MB: the new commit is made and checked there each time, and the copy is deleted. `seogo sync` does the same.
- **Others can write meanwhile.** Only while the files are put in their places a write waits. That took about 2 seconds with 20 changed files, and 6 seconds with 1,000 (a folder of 3,000 notes, on a computer
  with an SSD). **A write waits 5 seconds and then answers that nothing was written**, so with several hundred files at once, or on a slow disk, a write in that moment may have to be called again.
- Symbolic links, submodules, files in `.seogo/local/`, names that differ only in capitals, names that Windows cannot have (on Windows: rename them on the computer that made them), and a folder without all files of the repository (sparse checkout) are left to `git pull --rebase` by hand, with `seogo sync` too.
- A program that asks for a password or a key is never opened. Set up a credential helper or an SSH key that works without a question.

`seogo summary` says what came. Open the files again in an editor that has them open.

**A file that others took out of git stays here**, with `seogo sync` too, when it belongs to this computer: a `.gitignore` leaves it out, it is private memory, or it is registered with
`local_only = true`. The answer names it under `left`. git does not say whether somebody meant to delete it everywhere: then delete it here as well. A file that was simply deleted is deleted here.
`git pull` deletes both.

One seogo at a time opens chats of a folder; another one says so and opens nothing. A chat that was opened less than two minutes ago is not opened again, also when the client does
not list it: the step is `skipped`, and `again_in_seconds` says when it can be opened again. When the agent does not have the tools, or no server answers, the plan begins with that: run `seogo setup --apply` first, or `seogo serve --http` where the folder does not start its server at login. Without a server the chats can be opened all the same; without the tools none is opened, as a chat keeps those it began with.

`--open-chat`, `--open-chats` and `--tell-chats` alone do nothing but that: the other steps of `seogo setup` are not in that plan. seogo
never closes a chat, and opens none by itself: `seogo doctor` only says which rooms have none, as somebody may have closed one on purpose.
When `node_create` makes a room on a computer with a connection, `next` in its answer is the command that opens the chat of this room,
with the code of its plan. One yes to "make the room and open its chat" is enough then: the code fits this one chat, and when the
plan is another one by then, nothing is opened.

They are part of the plan like every other step: without `--apply` nothing changes, and the plan shows the difference in the
file and the commands (the address with the token as `<token>`). `seogo setup --apply` on a terminal asks which one to connect
when nothing was chosen yet. An agent that sets up a computer gets the list in the answer (`"status": "choose"`), asks its user, and
runs the command again with `--connect`. After that `seogo setup` keeps the section and the tools current without the options.

- **The section** stands between marker comments, before the first `## ` heading that has a text before it, and the rest of
  the file stays as it is. (Taking the section out again leaves the file as it was; only one that had no `## ` heading and no line
  end at its end can keep an empty line.) A section that nobody edited is replaced when its text or a value changes. An edited one stays, and
  the plan shows the difference. The text before the last change is kept next to the record below (`....before.md`).
- **Nothing is written** when the file has a text of its own about this (`context_bundle` or the folder), when it answers from
  another folder that is still there, or when the file or a folder on the way is a link.
- **What could not be looked at is not called done.** When the client does not answer, `--connect none` takes nothing back, says so
  and keeps the choice: run it again when the client is there. A command that lists something may take 5 seconds; after one that
  took longer the client is not asked again in this run. An entry in a list without a field seogo needs is an error, not "another one", and tools count
  as removed when the list does not show them any more. Tools with another address than this workspace has now stay, and the plan says so. One that is
  gone from the client's list has no tools to remove, so it can be disconnected.
- **The daily job** is noted with its id and a checksum of its text, so seogo knows its own job again after somebody gave it another name, and also in
  another version. The record says what is so: after a change seogo reads the jobs again, and when one was not made, changed or removed, the step is
  `failed` and the old choice stays noted. Without an id, every job for this folder is looked at (by the end of its name and the folder in its
  text). When there are several, none is removed: the step is `failed` and names them.
- **The weekly job** is noted in no file, because 0.6.1 does not read a record with a key it does not know. seogo finds it in the list of the client by its name,
  `seogo weekly <number of the folder> <folder>`: leave the beginning of the name as it is. `--weekly on` again changes the same job, and leaves its time unless you name one; a job that somebody edited stays as it is. `--connect none` removes it.
  A folder with the word `commit` or `sync` in its path gets none: 0.6.1 would take it for the daily job. The plan says so.
- **The hooks for long chats** go into `~/.orca/bots/<bot>/.claude/settings.json`, which counts only for the chats of this bot: `PreCompact`, and `SessionStart` after a compaction. Both run `seogo hook claude`, which reads no workspace, asks no server
  and always ends without an error. seogo changes only the characters of its own two entries; other hooks and settings stay as they are, to the letter. The text before is kept beside the record (`....before.json`). What was there before
  comes back to the letter when the hooks go out again, unless somebody changed the file meanwhile. Its rights stay on Linux and macOS; on Windows the file gets those of its folder, so rights that were given to this file alone are gone. A file that seogo cannot read or may not replace (no plain JSON, `hooks` of another shape, a link, a second name) is not touched: the
  plan shows the lines to put in by hand, and the rest of the setup goes on. `--compact-hook off` and `--connect none` work then too. `--connect none` takes the hooks out, and so removes them before seogo itself is removed; without seogo the entries do nothing. An upgrade alone writes nothing there; `seogo doctor`
  says when they are missing. That they are off is noted in `<folder>-<hash>.compact-hook-off.txt` beside the record.
- **A job for a folder that is not there** (moved, renamed) is removed only when you choose `--nightly commit` or `push` for the new folder, nobody edited
  it, and the folder above is there and not empty. Otherwise the plan only names it, as the folder may be on a drive that is not connected now. The weekly job of
  a folder that is not there any more is only named, with `--weekly on` or `off`.
- **The personas beside the chats** (`--panel "<name>"`, `--panel-group <field>`, `--panel-picture <path>`; `none` takes it away): [orca.md](clients/orca.md#the-people-beside-the-chats).
  The choice is in `<folder>-<hash>.panel.toml` there, and 0.4.0 does not read it.
- **What was chosen** is in `<config dir>/workspaces/<folder>-<hash>.clients.toml` on this computer, never in the workspace. Nothing in a workspace
  can choose a client, a file or a command: only its folder and the names of a room and a bundle go into the section (with the full path of `seogo` on this computer, for a shell that does not find it by its name; when `seogo` moved, `seogo setup` writes the new one), and a name with a
  quote, a backtick, `<`, `>`, `$` or a line break is refused. The name of the bundle may have letters, digits, `-` and `_` only.
- **`seogo doctor`** looks at the connections with the commands that list something: are the tools there with the address of this
  workspace, is the section current, does a chat have nearly the name of a room (a chat belongs to a room by its exact title; the name of a bot of this computer and `: ` before it, which Orca adds when one bot opens a chat of another, do not count), which
  rooms have no chat. When the client does not answer, it says that it cannot tell.
- **Connect only a folder you trust.** The connected agent reads the rooms and personas of the folder and acts on them with its own rights, also
  on texts that come with a later `git pull`.

---

## .seogo/client.toml

Optional, per project: lets `seogo bundle` run without arguments from a project folder. It is
found from the current folder upwards and holds no secrets (tokens are referenced by file).

| key | type | default | meaning |
|---|---|---|---|
| `workspace` | string | the folder holding `.seogo/` | seogo workspace (relative to that folder, or absolute; variables expanded). |
| `room` | string | none | Bundle target. |
| `bundle` | string | `"room"` | Bundle name. |
| `port` | integer | workspace `[server] port` | Server port. |
| `token_file` | string | workspace `[server] token_file` | Server token file. |
| `room_token_file` | string | none | File holding this room's token (outside the repository). |

---

## <a id="call-log-per-pc"></a>Call log (per computer)

Every MCP tool call to `seogo serve` (stdio or HTTP) and `seogo call` adds one JSON line to a
log on this computer, outside every workspace, so it is never committed. There is nothing to set in
`seogo.toml` or `.seogo/setup.toml`: the same build logs the same way on every computer after a
clone.

- Folder: `$SEOGO_LOG_DIR`; else `<config dir>/logs` on Windows (`%APPDATA%/seogo/logs`) and
  whenever `$SEOGO_CONFIG_DIR` is set; else `~/Library/Logs/seogo` on macOS; else
  `$XDG_STATE_HOME/seogo/logs` (`~/.local/state/seogo/logs`). `SEOGO_LOG=off` turns it off.
- Files: `calls-<UTC date>.jsonl`; a day file that reaches 5 MB goes on in
  `calls-<date>.1.jsonl`, `.2`, and so on. Files older than 14 days are deleted, then the oldest
  ones until the folder holds at most 50 MB (the current file is always kept).
- One line per call: `ts` (start, UTC), `call` (random id), `tool`, `ms`, `ok`, `bytes` (answer
  text), `transport` (`stdio`, `http`, or `call` for a command that did the work itself), `client` (`cli` for
  `seogo call`, and for `seogo memory add` through a server; `stdio` for a call a stdio server handed on, which
  only the HTTP server logs; not there for MCP clients), `seogo` (the version), `wrote` (write
  tools: whether the call changed anything; false for errors, dry runs, duplicates, unchanged
  targets, repeated requests and requests for approval), `pid`, `workspace`, `room` (when the
  connection is bound to a room), `args`, `error` (`code` and `message`) on failure, and `steps`:
  milliseconds and count per named step inside the server (`wait.thread`,
  `snapshot.signature`, the change check before every call; `snapshot.wait`, waiting for
  another call's reload; `write.lock`, `write.check` (the check before a write),
  `read.files` (the files that a write is about, before it begins, such as pictures to be registered),
  `snapshot.in_memory`, `write.catch_up`, `publish.wait`, `write.files` and `disk.sync` (flushing files to disk) in a write;
  `snapshot.reload`, `load.memory`, `load.graph`, `graph.sources`,
  `graph.relations`, `bundle.render`, `check.*` for each part of `workspace_check`, including its git
  questions). A call still running after 10 s also writes an `"event": "running"` line, so a
  call that never finishes leaves a trace. `seogo log-incident` adds an `"event": "incident"`
  line for a call a client saw time out or fail: `ts`, `tool`, `room`, `kind` (`timeout` or
  `error`), an optional short `note`, `workspace`, `seogo` (see
  [server-outage.md](server-outage.md)). Incident lines are not counted as calls.
- Never logged: argument values. Strings and lists are logged by length (`"str:16"`,
  `"list:2"`), objects by key count; numbers and booleans as they are. Nor error messages, which name nodes, personas and
  files: an error is logged as its code, the length of its message (`chars`) and a 12-digit
  `hash` of the message, so repeats of one error can be matched (`{"code": "not_found",
  "chars": 31, "hash": "3f2a..."}`). The message is hashed after the values of `room_token`,
  `confirm`, `text`, every key naming a token, secret or password, and every run of 24 or more
  hex digits are replaced by `<redacted>`.
- `seogo doctor` shows the folder and, for the last 24 hours, the number of calls, failures
  (and how many were not caused by the request, such as internal errors or `busy`), and calls
  that took 10 s or more or never finished; either of the last two makes it a warning.

---

## Environment variables

| variable | read by | meaning |
|---|---|---|
| `SEOGO_WORKSPACE` | CLI | Workspace folder when `--workspace` is not given (default: current folder). |
| `SEOGO_CONFIG_DIR` | local config | Per-user config folder (default `%APPDATA%/seogo`). |
| `SEOGO_STATE_DIR` | server, `seogo call`, `memory add` | Folder for instance locks and request numbers (default `%LOCALAPPDATA%/seogo`). A command finds the running server only when both use the same folder. |
| `SEOGO_LANG` | `seogo summary`, `seogo doctor`, `seogo guide`, `seogo init` | Language of their text, e.g. `ko` or `ko_KR.UTF-8` (default: that of the folder; for `guide` English). For `init` the proposed language of the first persona; without it that of the computer. |
| `SEOGO_LOG_DIR` | server, `seogo call`, `log-incident`, doctor | Folder for the call log (see [Call log](#call-log-per-pc)). |
| `SEOGO_LOG` | server, `seogo call` | `off` turns the call log off. |
| `SEOGO_PRIORITY` | server (Windows) | `inherit`: keep the CPU, disk and memory priority the server was started with instead of raising a low one to normal. |
| `SEOGO_WATCH` | server | `off`: no file watcher; check every source on every call (`[idle] watch = false`). |
| `SEOGO_ACCEPT_MODE`, `SEOGO_ACCEPT_QUIET_MS`, `SEOGO_ACCEPT_MAX_DELAY_MS` | server | Override `[accept] mode`, `quiet_minutes` and `max_delay_minutes` (in milliseconds). For tests. |
| `SEOGO_IDLE_QUIET_MS`, `SEOGO_IDLE_MAX_DELAY_MS` | server | Override `[idle] quiet_ms` and `max_delay_ms`. |
| `APPDATA`, `LOCALAPPDATA`, `USERPROFILE`, `HOME`, `XDG_CONFIG_HOME` | path expansion | `%VAR%` and `$VAR` in token files, the room token file, `import_roots`, the mirror path and client paths are replaced by these; `~/` is the home folder. Without `APPDATA`/`LOCALAPPDATA` they fall back to `$XDG_CONFIG_HOME`, else `$HOME/.config`; without `USERPROFILE`, to `$HOME`. |
| `SEOGO_TEST_PANIC_TOOL` | server | Test suite only. |

seogo sets (does not read) `SEOGO_COMMIT_RESULT` and `SEOGO_CHANGE` for hooks.
