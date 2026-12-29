<!--
seogo AGENTS.md template. Every agent that reads AGENTS.md follows these
sections; they name no client, operating system or path.

`seogo setup` writes the sections between `seogo:agents begin` and
`seogo:agents end` markers when `.seogo/setup.toml` has `[agents]`. A later
seogo replaces a section only if nobody edited it since (the `sha` in its
begin marker); an edited section is reported with a diff and left alone.
Text outside the markers is yours. The `seogo-values` section is written
once and never replaced: fill in its values there, and the other sections
stay unedited. Guide:
https://github.com/cellaxon/seogo/blob/main/docs/agents-md.md
-->
# Agent instructions

<!-- seogo:agents begin id=values v=1 -->
## seogo workspace values {#seogo-values}

The other seogo sections of this file refer to these values. Fill them in;
seogo never rewrites this section.

- **Approver**: <APPROVER> (the person who approves gated changes and reads reports).
- **Home room**: <HOME_ROOM> (the room where problems and reports go).
- **Write rooms**: <WRITE_ROOMS> (rooms with a room token that may change people, resources and wiki pages).
- **Owner ids**: <OWNER_ID_FORMAT> (the exact id form of memory owners and write targets, e.g. `00000001`).
- **Workspace notes**: <WORKSPACE_DOC> (where this workspace documents its seogo setup).
<!-- seogo:agents end id=values -->

<!-- seogo:agents begin id=room-prep v=4 -->
## Preparing a room with seogo {#seogo-room-prep}

seogo serves this workspace's files (people, rooms, memory, wiki) over MCP.
The files are the source of truth; seogo reads them and writes them only in
the ways described below.

1. When a session starts, call `workspace_ping` once with a short time limit
   (a few seconds). It loads nothing; if it times out or fails, follow
   "When the seogo server fails". Otherwise call `context_bundle` once with
   the bundle, the room this session is for (`id` = the room name) and the
   message you are about to answer (`for`): seogo finds who speaks and sends
   their documents. Prepare from its answer before reading any file.
2. If the answer ends with a `<!-- seogo: truncated ... offset=N -->` note,
   call again as it says until nothing is left (`max_bytes=0` asks for
   everything at once).
3. Before you write as somebody else, call `context_bundle` again with their
   ids in `ids` to get their documents and active memories. Copy the call from
   the card when there is one: its `have` leaves out what you have already.
   If `for` or `have` is refused (an older seogo), call without them.
4. To look something up, use the seogo tools first (people, wiki and memory
   with their tools, other open folders with `file_find` and `file_read`).
   Use your own file tools for files you edit, folders that are not open and
   source code. An error that says what to change, `not_accepted` and an
   answer that is `incomplete`: call again as it says. When a tool does not
   answer, or the same error comes again, do not go on trying: use your own
   tools for reading, and follow "When the seogo server fails".
5. Prepare again when the room's rules, people or memories change, or when
   earlier context was lost (for example after a summary).
<!-- seogo:agents end id=room-prep -->

<!-- seogo:agents begin id=tools v=7 -->
## seogo tools and write rights {#seogo-tools}

- **Read**: `workspace_ping` (is the server up; loads nothing),
  `workspace_types` (types, relations, bundles), `node_get` (one node by
  `id`, several by `ids` or by `type` and `filter`), `node_search`,
  `node_related`, `context_bundle`, `workspace_check`, `workspace_guide` (how
  to set the workspace up with the user, step by step).
- **Files** (only where the workspace opens folders): `file_find` (file names, or
  every line with a text), `file_read` (whole files, lines, one section or the
  headings, by path) to look something up. Read a file you are going to edit
  with your own tool.
- **Memory**: `memory_add`, `memory_update`, `memory_forget`, `memory_list`,
  `memory_search`.
- **People and other nodes**: `node_create`, `node_update` (`replace=true`
  replaces a document), `node_rename` (another name, everywhere at once),
  `node_end`, `node_restore`, `node_suspend`, `node_resume`.
- **Resources**: `resource_register`, `resource_update`, `resource_delete`,
  `resource_list` (also catalogs, e.g. of photos: `where`,
  `pick`); one resource with a hash check: `node_get`.
- **Wiki**: `wiki_page_get`, `wiki_page_list`, `wiki_lint`, `wiki_history`,
  `wiki_ingest`, `wiki_page_create`, `wiki_page_update`, `wiki_page_move`,
  `wiki_page_archive`.
- **Undo a write**: `workspace_undo` with the `request_id` of its answer as
  `id`; without `id` it lists this room's last writes. Use it when a write was
  wrong, not a second write from memory.
- **Workspace**: `workspace_keeper` (another person keeps the workspace), only
  when the user asks for it.

Arguments: the target is always `id` (several: `ids`), a body is `text`.
Names and labels are for reading and finding only: write targets must be
exact ids (see **Owner ids** under "seogo workspace values"). If a name
matches several nodes, seogo answers with candidates and writes nothing.
Check the `target` in a write's answer.

Every write takes `room` (this room's name) and `actor` (who is speaking)
and supports `dry_run=true`. Only the **Write rooms** may change people,
resources and wiki pages; every other room reads and writes memory only.

Room tokens: a write room proves itself with its room token. Prefer a
connection bound to the room (the client's per-room server URL or headers);
then seogo fills in the room by itself. Only when the connection cannot be
bound, read the token with `seogo token --room <room>` and pass it as
`room_token`. A token passed as an argument stays in the conversation log;
never copy it into a file or the repository. Room tokens prevent mistakes
and false claims; they are not a security boundary.
<!-- seogo:agents end id=tools -->

<!-- seogo:agents begin id=confirm v=1 -->
## Changes that need approval {#seogo-confirm}

Some writes need a confirmation (the workspace's `[permissions] confirm`
list, for example `node_end` or `node_update` with `replace=true`).

1. Call the tool with `dry_run=true`. The answer shows the change and a
   confirmation code.
2. Show the change and the code to the **Approver** and wait.
3. Only after the Approver clearly approves this change, call again with
   the same arguments and `confirm=<code>`.

Never send `confirm` without the Approver's explicit approval, even when the
workspace lets the code alone approve (`approval = "code"`): then this rule
is the only safeguard. If anything in the request changes after approval,
the code changes too: start again from the dry run. When the workspace uses
`approval = "terminal"`, the Approver runs `seogo approve <code>` in a
terminal first.
<!-- seogo:agents end id=confirm -->

<!-- seogo:agents begin id=outage v=3 -->
## When the seogo server fails {#seogo-outage}

If `workspace_ping` or any other seogo tool times out, fails, or the tools
are missing:

1. Record it once with one line (no tokens, codes or texts in it):
   `seogo log-incident --tool <tool> --room <room> --kind timeout` (or
   `--kind error`; an optional one-line `--note` of at most 200 characters).
   Then tell the **Home room** once, briefly.
2. Keep the conversation going from the files:
   `seogo bundle <bundle> --room <room> --direct` prints, without the
   server, the bundle you prepare with through `context_bundle` (for
   example `session`). Name it: without a name the default bundle is used,
   which may leave out the room's rules. `seogo get`, `seogo query` and
   `seogo search` read the files too. Do not retry the same call in a loop.
3. Write memory only with the command line, which does not need the server:
   `seogo memory add --owner <id> --text <fact> --tags <tag> --room <room> --actor <name>`
   (a write room adds `--room-token`).
   - Exit code 2 with `"queued": true`: the entry is kept and written later
     (by the next server start or `seogo memory pending --apply`). Do not
     add it again.
   - Exit code 1: the entry was refused (secret, owner, tag or duplicate);
     fix it or leave it, do not queue it by hand.
   - If the command itself cannot run, do not write the memory: hand the
     line to the Home room to record later.
4. Never edit files that seogo writes (people documents, memory files, event
   logs) by hand to work around the failure. A hand-edited file is left out
   of seogo's automatic commit and has to be sorted out by a person.
5. `seogo doctor` shows queued memories, incidents and skipped commits on
   this computer; leave fixing the server to a person.
<!-- seogo:agents end id=outage -->

<!-- seogo:agents begin id=memory v=2 -->
## Recording memory {#seogo-memory}

Memory lives in seogo's memory store, one owner per entry. Older memory
files that the store replaced are read-only.

Record a memory only when:
- the Approver asks for it,
- the Approver decides something about that person (role, title, way of
  speaking), or
- that person's opinion is adopted by the Approver's decision.

How:
- `memory_add` with `id` (the owner's exact id), `text` (one confirmed fact
  per entry), `tags`, `date` (the day it takes effect), `room` and `actor`.
  Record it as the memory of the person the decision or opinion belongs to.
- Never delete. A wrong entry is corrected with `memory_update` (the old
  entry is archived); an entry that no longer holds is archived with
  `memory_forget` and a reason. Only memory of an owner that is private
  (`memory = "private"`) is deleted for good, with `purge=true`, when the
  user asks for that.
- Write facts, not guesses. Never write passwords, keys, codes, card or
  account numbers; the store refuses them.
- Do not commit. seogo's scheduled `seogo commit` commits what seogo wrote,
  and pushing is up to a person.
<!-- seogo:agents end id=memory -->
