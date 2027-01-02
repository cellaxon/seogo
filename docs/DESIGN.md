# seogo design

Status: describes seogo 0.7.0. Behaviour that later versions may change is marked in [compatibility.md](compatibility.md).

## 1. Product definition

**seogo is a place to hear from several AI personas. It keeps rules, personas, memory and research as
plain files and serves them, so every session starts from the same context and leaves behind what it
learned.**

It does this in three layers over one core. The context layer gives a session everything it needs in
one call, the persona layer keeps who the agents are and what they remember, and the wiki layer
keeps the pages they write from their sources. seogo loads a workspace of Markdown (with
frontmatter), JSONL, TOML and YAML files into an in-memory graph and serves it over MCP. The files
stay the source of truth: seogo reads them, keeps an index, and (when allowed) writes them back
safely.

```
+--------------------------------------------------------------------------+
|  Context layer      bundle: everything a session/agent needs, one call   |
|  Persona layer      personas: identity, voice, memory, groups, states    |
|  Wiki layer         LLM-maintained pages: ingest, links, index, log, lint|
+--------------------------------------------------------------------------+
|  Core: graph | index | search | write safety | history | backends        |
+--------------------------------------------------------------------------+
|  Files: Markdown, JSONL, TOML, YAML  (+ optional SQLite memory store)    |
+--------------------------------------------------------------------------+
```

Design rules:

- **Files are the source.** No hidden database is authoritative. The optional SQLite memory
  backend can always be exported to Markdown and back without loss.
- **Configuration, not code, describes a workspace.** Folder layout, file names, node types,
  relations, roster rules, templates and bundles live in `seogo.toml`. Presets ship common
  shapes (persona team, wiki); nothing workspace-specific is compiled in.
- **Read-only by default.** Every write path is opt-in per type, per document and per caller.
- **Safe writes.** Dry run, allow-lists, atomic multi-file transactions, conflict detection,
  an audit log, archive-instead-of-delete.
- **No surprises.** The server never runs a shell. It uses the network beyond its own loopback
  listener only to fetch what your other computers pushed, when you turned that on
  (`seogo setup --apply --receive`). It changes the git repository only for that and for the
  opt-in daily commit (`[commit.schedule]`); otherwise it only asks git what it has.
  Hooks are opt-in argv commands read only from the per-computer local config outside the workspace
  (`seogo check` prints its path), so `git pull` can never add a command this computer runs; a
  `[hooks]` table in `seogo.toml` is ignored with a warning. Everything else that changes a repository is a
  separate CLI command.
- **Client-neutral core.** The crate, server and CLI know no client by name; client
  integrations are templates and documents under `adapters/` and `docs/clients/` (section 8).

## 2. Core

### 2.1 Graph model

- **Node**: `type`, `id`, `fields` (JSON values), `docs` (named text documents with their file
  path), `label`, aliases.
- **Edge**: `relation`, `from`, `to`. Traversal works in both directions (`name` outgoing,
  `<-name` incoming).
- System fields: `_path`, `_name`, `_stem` (where the node came from).

### 2.2 Sources (how files become nodes)

| kind | one node per | notes |
|---|---|---|
| `files` | matching file | Markdown frontmatter / TOML / YAML / JSON become fields; the text is the `body` doc; regex `extract` adds fields |
| `dirs` | matching folder | listed files become docs (`IDENTITY.md`, ...), `detail` globs add more docs; `extract` can read fields from docs |
| `records` | record in a JSONL/JSON/TOML/YAML file | optional `where` filter and key template |
| `events` | key in an append-only event log | replayed in (effective date, recorded time, event id, line) order, so lines merged from several computers give the same result everywhere: `create` / `update` / `end` / `reopen` / `suspend` / `resume` ops, status field, `clear_value`, no-future check. With `event_id` and `recorded` set, seogo writes a ULID and the UTC time into every event (both stay off the node); the same event id twice is an error, and an id created twice (two computers before a sync) is reported with both lines. Write tools take an optional `date` for changes that took effect earlier. New ids are ULIDs unless `write.id_width` asks for numbers |
| `sections` | heading section of a Markdown file; a heading ending in `{#anchor}` uses the anchor as its id (stable when the title changes; the title stays in `heading` and is stripped of the anchor in the text) | turns long rule documents into addressable nodes |
| `inline` | record written in the config | for small fixed things (e.g. a virtual "home" room) |

Several sources can feed one type; nodes are merged by id, and `require_all_sources` checks
that, e.g., every roster record has a folder and vice versa.

### 2.3 Fields, aliases, checks

- `derive`: regex-replace one field into another (e.g. a short label).
- `aliases`: fields used for lookup; `alias_split` adds parts (e.g. text in parentheses).
  The ids and file names of a configured type's nodes are aliases too. Lookup (2.4) never
  guesses.
- `maps`: small lookup tables usable in templates (`{map.dept[team]}`).
- `checks`: `pattern`, `unique`, `count_per_group`, `equal_fields`, `require_files`, `doc_size`. `seogo check` runs them all.

### 2.4 Lookup rules

Tools that take a node `id` (or `ids`) find nodes the same way (wiki pages resolve their own
way, by path, title or file name):

1. Only nodes of `type` count when the tool's `type` is given.
2. **Exact id.** One node with that id: found. Several (types may reuse ids, e.g. a room `08`
   and a team `08`): ambiguous; the later steps are not tried.
3. **Exact alias**, normalised (case and whitespace ignored): an alias field, the id, the
   file name, and the `alias_split` parts. One node: found; several (a room and a team both
   called "Strategy"): ambiguous.
4. **Substring** of an alias, for reads only. One node: found; several: ambiguous.

Write targets stop after step 3 (a partial name never picks what to change). An ambiguous
lookup is an error with code `ambiguous`, never a pick: the message names the candidates by
type and id and says what to add, `type` when they differ in type, else the id of one of
them. `node_get` and `node_related` also put `candidates` (`type`, `id`, `label`, `status`,
at most 20) in the error object and that advice in `hint`. With `type` (or that id) the same
call finds exactly one node. Ids are not unique across types, so answers name nodes by `type`
and `id` together (`node_related` also gives `via_type`).

### 2.5 Relations

| kind | meaning |
|---|---|
| `field` | `from.field` value(s) point at the `to` node whose `target_field` matches |
| `same_field` | nodes sharing a field value (teammates, reports-to-lead with filters) |
| `table` | rows of a Markdown table in a doc; `strict` validates every row (cell count, unique, target exists and passes `to_where`, `verify` cells against templates) |
| `links` | Markdown links `[text](path)` |
| `parent` | folder hierarchy |
| `cross` | every `from` (filtered) to every `to` (filtered), e.g. "all active members are in the all-hands room" |

### 2.6 Filters

One structure everywhere (config, `node_search`, `node_get`, bundle cases). Tools also take a short form: `{"status": "active", "team": ["01", "02"]}` (all must hold; a list means `in`).

```toml
{ field = "status", eq = "active" }
{ field = "team", in = ["01", "02"] }
{ field = "id", matches = "^0[1-8]$" }
{ field = "advisor", exists = true }
{ all = [ ... ] }  { any = [ ... ] }  { not = { ... } }
```

### 2.7 Index, search and refresh

- All sources are read at start. A cheap signature (path, mtime, size of every source file and
  folder listing) tells whether anything changed; then the graph is reloaded. The CLI compares it
  before every call. A server watches the source folders instead and applies changes in the
  background when it is idle (at the latest after a set delay), looking only at the reported paths,
  with the signature of everything compared every 10 minutes; reads answer from the loaded
  snapshot at once and say when changes are waiting. Writes compare only the files they change
  and check the result in memory; `workspace_check` compares the signature first. See [config.md](config.md#background-work-and-the-file-watcher).
- Search: in-memory, case-insensitive, all terms must match; results are grouped by node with
  the matching passages (doc, line, snippet). Memory search uses SQLite FTS5 (trigram) when the
  SQLite backend is selected and an equivalent scan for Markdown; final matching is shared so
  both backends return the same results.
- Similar memory entries: only when no entry holds every word as written, `memory_search` looks
  through the same entries (owner, archived or not, answered but not saved yet) once more with
  looser rules (`src/memory/loose.rs`): spaces and signs do not count; Korean particles and verb
  endings do not count; in a query of three words or more, question words do not count and more than half of the words
  are enough, rare ones counting more; a loan word matches the same word in the other script by the sound of
  its consonants. Such an answer has `similar: true` and a `note`; order and paging are as always. An answer of the
  exact search never changes, and nothing that decides by what it finds (such as the duplicate check of
  `memory_add`) uses the looser one. A query of more than 50 words is not searched for this way. The
  word tables are in `src/memory/korean.toml`. The looser search reads every entry, so a query
  that finds nothing as written takes about 2.5 to 3.5 times as long (with 10,000 entries on one computer
  130 ms instead of 53 with Markdown, 69 ms instead of 21 with SQLite).
- `as_of` (planned): replay event logs only up to a date for point-in-time questions.

### 2.8 Write safety (applies to every write tool)

- Disabled unless `[write] enabled = true`; per-type, per-doc, per-caller allow-lists.
- `dry_run`: returns the list of files, each with its number of added and removed lines and a
  line diff (one hunk per place that changes); nothing is written. A long diff is cut short, the
  numbers are always those of the whole change.
- Atomic transaction: stage every file as a temp file next to the target, then rename one after
  the other, comparing each target again right before its rename; if anything fails, restore from
  the staged backups, with a journal that the next write rolls back after a crash. A file that
  another program has open is waited for (2 seconds) before the write takes the writer lock. What this
  does and does not guarantee is in [write-guarantees.md](write-guarantees.md).
- Conflict detection: a target changed since it was read -> the write is refused.
- Audit log (JSONL): time, actor, caller tag, tool, target ids, files with before/after hash.
- Delete means archive (status change or archive section); real removal needs `purge = true`,
  a type that allows it, and the confirmation token returned by the dry run.
- Gated operations (`[permissions] confirm`) need a person. With `approval = "terminal"`
  (default) the dry run records a pending approval in `.seogo/local/approvals/`; the owner runs
  `seogo approve <code>` in an interactive terminal, reads the diff and answers y; the agent
  then calls again with `confirm=<code>`. Resending the code alone is refused. Each approval
  is bound to its operation, used once and expires after 30 minutes. This guards against
  mistakes and agents acting alone; it is not a security boundary: anyone at this computer's
  terminal, an agent given a real terminal, or an agent that can write files in the workspace
  (it can edit the pending approval file) can approve. `seogo approve` shows control
  characters as `\u{..}` so a diff cannot hide what it changes, and asks for a full "yes" when
  a diff is cut short. Codes are 128 bits of SHA-256 over the plan. `approval = "code"` keeps the
  simpler resend-the-code flow for setups without a terminal (approval in chat): the dry run
  returns the code, the owner reads the change and says yes, and the agent calls again with
  the code. In this mode **the agent can approve by itself**: the code is in the answer it
  already has, and nothing in seogo can tell whether the owner agreed. The only guard is the
  instruction the agent follows (for example a rule in the workspace's agent guide). Use
  `terminal` where a person's approval must be required.
- Event logs are only ever appended to.
- Paths are resolved inside the workspace; `..`, absolute paths and symlinks are refused.

### 2.9 Memory store and backends

Memory entries: `id, owner, text, tags, date, created, updated, status (active|archived),
source, reason, expires?`. Owners are graph nodes (any configured owner type).

| backend | storage | good for | trade-offs |
|---|---|---|---|
| `markdown` | one file per entry, `<dir>/<owner>/<id>.md`: a frontmatter (`format: seogo-memory/1`, id, owner as `<type>:<id>`, date, tags, status, created, updated, source, reason, expires) and the text as body | review in git, human reading, merges cleanly when several computers sync, small to medium volume | slower search on very large stores |
| `sqlite` | one table + FTS5 trigram index, WAL mode, transactions | large volume, fast search, many writers | the database is a binary per-computer file that git cannot merge, so git carries a copy as entry files, which `seogo commit` and `seogo sync` write by themselves ([below](#sqlite-and-git-the-export-folder)) |

- Markdown entry files are read tolerantly (BOM, CRLF, trailing spaces, `#` comment lines and
  unknown keys are accepted). A file that cannot be read is skipped and reported by `seogo check`
  as `memory: <file>: <reason>`; every other entry still loads. A file written by a newer format
  version is refused with "upgrade seogo". Memory ids are ULIDs; older ids keep working.
- The earlier layout (one `<owner>.md` per owner with Active and Archived sections) is still read
  and written in place. `seogo memory upgrade [--dry-run]` converts it to one file per entry
  without changing any entry.
- Switching: `seogo migrate --from markdown:./memories --to sqlite:./memories.db` (and back).
  Refuses a non-empty target unless `--merge` (by id, newer `updated` wins, conflicts reported)
  or `--force`; `--dry-run` shows counts and differences; the source is never deleted; after
  writing, counts and per-entry hashes are verified. Refuses while a server holds the store.
- Round trip markdown -> sqlite -> markdown gives the same entry files byte for byte when the
  Markdown is in the current one-file-per-entry layout and both steps use the workspace's owner
  type (`seogo migrate` run inside the workspace does; without one, owners are written as bare
  ids). Entries in the older one-file-per-owner layout come back in the new layout, with the
  same content. Per-entry hashes are compared after every migration.
- `seogo import`: reads legacy Markdown memory files (bullets under `##` sections, optional
  `YYYY-MM-DD` prefix, placeholder lines skipped by regex) and records `source = <path>:<line>`
  for every entry. `--dry-run` reports per-owner counts and unparsed lines.
- `seogo export`: writes the configured store as Markdown to a folder of your choice. Nobody has to
  run it for git: a sqlite store is exported by `seogo commit` and `seogo sync` (next section).
  Entries of private owners are left out and counted (`left_out`); `--private-only` takes only them.

#### sqlite and git: the export folder

The database file stays on its computer. What git carries is a folder next to it with one entry file per
entry, in the Markdown backend's format: `memory.db` -> `memory-export/<owner>/<id>.md` (all
entries, archived ones too). The name is derived from `memory.path`; there is no setting.

**Out: just before a commit.** `seogo commit` (by hand, on the daily schedule, or inside
`seogo sync`) first saves every write that was accepted but still waits
(`Workspace::save_waiting_writes`: the `seogo memory add` queue, and what this process holds in
memory), adds what other processes hold (the pending files of running or killed servers, read
without disturbing them), then writes the entry files that are missing or differ and commits them
with the rest. An unchanged entry leaves its file alone. Nothing is written while idle: that would
leave uncommitted files in the work folder between commits, which stops `git pull --rebase`, and
would add nothing, since a change is only shared by a commit. All files are staged before the
first is switched, so a full disk changes nothing; the commit then fails with an error instead of
leaving memory out. A crash in between is finished by the next commit, which commits every export
file that says what the store says, whoever wrote it.

**In: when the store is opened and when the folder changes.** After a `git clone` there is no
database; the first use creates it from the files, every field included. After a `git pull` (also
the one inside `seogo sync`) changed files are taken in; a running server's file watcher sees them.

**Both changed.** `.locks/<db>.export.json` remembers, per computer, the version of each entry that
database and file last agreed on:

| changed since then | result |
|---|---|
| only the file | the store takes it (also an edit by hand) |
| only the store | the next commit writes the file |
| both | the later `updated` wins (the file on a tie). The other version is kept as an archived entry with `source: conflict-of:<id>`. If it differs only by still being active (the kept version was made from it), there is nothing to keep |
| neither, but one is an older version (an old branch is checked out, an old database copy was put back) | the later version wins |
| missing on one side | it is added there; seogo never deletes an entry because the other side has none |

Conflicts are named by `seogo doctor`, `seogo check` (`memory_conflicts`), the commit answer
(`memory_export`) and memory write answers for 30 days. When two computers changed the same entry and
both committed, git itself reports the conflict and `seogo sync` stops, as with Markdown. A file
that cannot be read (conflict markers) is reported and never overwritten; the store keeps its version.

**What git sees.** The managed `.gitignore` block lists the database files, also without
`.seogo/setup.toml` (`seogo sync` writes it; `seogo commit` never takes a database). `seogo doctor`
warns when the database is tracked or an ignore rule keeps the export folder out, and says how many entries wait for the next commit. Before `git rm --cached` of a
tracked database, run `seogo commit`: pulling that removal deletes the file on the other computers, which
then fill a new one from the export folder. So run `seogo sync` on them first.

`[commit] paths` does not have to list the export folder: it is committed anyway, and the commit
answer (`memory_export.auto_included`), the sync answer (`notes`) and `seogo doctor` say so. The
list still holds for every other file but `seogo.toml` after `workspace_keeper` (`auto_included`, `notes`). To keep memory out of git, ignore the folder in `.gitignore`
(`/memory-export/`): seogo never adds ignored files. A clone then has no memory. Files that are
already committed stay in git (and keep being updated) until `git rm -r --cached memory-export`, and
stay in its history after that.

**Stores from before.** The first `seogo commit` writes the folder and puts every entry, archived
ones too, into git as readable text; decide about the ignore rule before it if others can read the
repository. A folder exported by hand under
another name is left alone and no longer needed. After `seogo migrate --force` into the database,
entries that are only in the export folder come back; delete their files too. After switching to the
Markdown backend, delete the export folder.

The code (`memory/export.rs`) wraps a store through the `Backend` trait and knows nothing of SQLite.

#### sqlite in a server: memory first, file when idle

With `memory.sqlite_sync = "idle"` (the default) a server copies the database
file into an in-memory database at start (SQLite backup API, one consistent
snapshot). Every read, write and search, and the FTS5 index, use that copy.
Command-line tools (`seogo memory add`, `migrate`, `export`, ...) and
`sqlite_sync = "immediate"` use the file directly, as before.

The file has other writers (the command line, other server processes, e.g. a
stdio server next to the HTTP one), so the copy is never written back whole. A
sync, in one write transaction on the file:

1. finds the rows others changed since the last sync: `PRAGMA data_version`
   says whether anyone else committed, and a list of `id -> digest` as last
   agreed with the file says which rows;
2. writes the rows this server changed (by id, `INSERT ... ON CONFLICT DO
   UPDATE`). A row changed on both sides keeps the later `updated` (the
   file's on a tie); each such row counts as a conflict and is logged;
3. copies the other writers' rows into memory.

Other writers' rows reach the copy without waiting for a sync of ours: the
file watcher ([config.md](config.md#background-work-and-the-file-watcher))
sees the database file change and its idle reload checks `data_version` (so
does every call where no watcher runs, and every write call). The check is
skipped while a sync runs, so a read never waits for the file.

When: the sync is the `memory_sync` job of the workspace's idle scheduler, the
same one that applies outside file changes, with the same settings (this computer's
local config `[idle]`, or `SEOGO_IDLE_QUIET_MS` and `SEOGO_IDLE_MAX_DELAY_MS`):
after `quiet_ms` (2 s) without calls, or `max_delay_ms` (30 s) after the first
unwritten change even when calls keep coming, every `full_check_minutes` while
idle, and at shutdown: stdin closed, Ctrl+C, SIGTERM (Unix), console close,
logoff or shutdown (Windows). A failed sync is tried again after 5 s. No
setting is needed, so a clone on another computer behaves the same.

State: memory write answers, `workspace_check` and `/health` show
`memory_sync` (`pending`, `last_sync`, `last_sync_ms`, `conflicts`, `written`,
`imported`, `recovered`, `last_error`). Each server keeps
`.locks/<db>.sync-<pid>-<n>.json` next to the database for `seogo doctor`. The
call log has every sync (`"event": "apply"`, `"job": "memory_sync"`, reason,
changes written, `ms`, `conflicts`) and, inside calls, the steps `memory.pull`
(other writers' rows picked up) and `memory.pending_file` (the pending-file
write).

**Risk of losing writes, and what limits it.** A change lives in memory until
the next sync. So that a server that is killed (Task Manager, `kill -9`,
stopping the seogow task, a crash) or loses power does not lose it, every
change is first appended to `.locks/<db>.pending-<pid>-<n>.jsonl` and flushed
to disk (`fsync`) before the write call returns; the file is emptied after
a sync that left nothing unwritten. The next server start writes the rows of
pending files whose server is gone (later `updated` wins, so a newer
command-line write is kept) and deletes them; `seogo doctor` reports them
meanwhile. A line in it that is no entry goes to `.locks/<db>.damaged.jsonl`;
`seogo doctor` speaks of it, and seogo never deletes that file. What remains:

- Until a server starts again, other readers of the file (the command line,
  `seogo export`) do not see a killed server's last changes. `seogo commit`
  and `seogo sync` do: they read the pending files.
- A disk that loses data it reported as written (no power-loss protection),
  or a pending file deleted by hand, loses those changes.
- Another server does not see this server's changes until its next sync (at
  most `max_delay_ms`, 30 s); a command-line write is seen by the server at
  its next idle time (or its next write call).
- Two servers changing the same row between syncs: the later `updated` wins,
  the other change is overwritten (counted in `conflicts`). Memory updates are
  rare and usually append-only, so this is rare too.
- Copy the database file only while no server holds unwritten changes
  (`seogo doctor`: 0 waiting), or stop the server first.

`immediate` has none of these delays; choose it when other programs read the
database file while the server runs.

### 2.10 Server runtime

- Transports: Streamable HTTP on `127.0.0.1` (shared, one per computer and workspace) and stdio
  (development, tests, single-client setups). A stdio server hands its calls to the HTTP server while
  one runs, through `POST /call` (`src/client.rs`, the same way and rules as `seogo call`), looking for it at every call.
- Auth: random token generated on first start, stored outside the workspace; part of every
  URL (`/mcp/<token>`, `/health/<token>`, `/bundle/<token>`) so clients that can only store a
  URL work. Wrong tokens get 404.
- `GET /bundle/<token>?name=&target=&people=&include=&workspace=` returns a bundle as text; the
  `seogo bundle` CLI asks it first and reads the files itself when no server answers (the
  output is identical either way).
- `GET /panel?workspace=&group=&picture=` returns the personas who work now and the rooms as JSON, for `seogo panel`. Only with the bearer header: there is no address
  with the token in it.
- `GET /hello?nonce=...` (no token) answers `{"proof"}`: an HMAC-SHA256 of the nonce and the port
  under the server token. A command (also `status`, `bundle` and `doctor`) asks this first and sends its token and request, on the same
  connection, only when the proof fits: the port in the state file may be that of a server that
  is gone, with another program on it by now.
- `POST /call` (bearer token) runs one tool for the command line: `{"workspace", "config", "tool", "args"}` ->
  `{"seogo": version, "is_error", "text"}`. `seogo call` and `seogo memory add` use it when a server
  holds the instance lock of the workspace, so that writes go through one process. Permissions
  are the server's, so a command with another config file (`--config`) is refused (412); they
  are those of an unbound connection: `room`, `room_token`, `actor` and `confirm` come from
  the arguments and follow the same rules as without a server.
- Request numbers: a write with a `request_id` runs at most once. `src/requests.rs` alone keeps
  the numbers, one small file each in `<state dir>/requests/<workspace>/` (per computer, outside the
  workspace), shared by servers and the command line. See
  [write-guarantees.md](write-guarantees.md#one-write-per-request-number).
- Undo: `src/undo.rs` keeps for every write with a number what was there before, one small file each in
  `<state dir>/undo/<workspace>/`, and plans the write that undoes it from that. It is recorded in the two places every
  write goes through (`write::finish` and the memory tools), so an undo has a record like any write. See
  [write-guarantees.md](write-guarantees.md#undoing-a-write).
- Single instance per workspace: exclusive lock file + port bind check.
- Memory: of a wiki page the snapshot has the links, front matter and hash. The text is read from the file when a read
  needs it and dropped after 10 minutes without use (`src/page.rs`); a file changed since the snapshot was loaded is
  answered as it is now. Writes that are answered but not saved keep their text in memory.
- Concurrency: reads use an immutable snapshot. Writes of every process take the workspace's writer
  lock (`src/writer.rs`): an OS lock on `.seogo/local/write.lock`, in-process turns for the
  threads of one process, and `keep` for a process that must stay the writer between writes. See
  [write-guarantees.md](write-guarantees.md#one-writer-at-a-time). Hash checks remain for people and other programs.
- `seogo status` / `GET /health/<token>`: `ok`, `name`, `version`, `workspace`, `pid`, `started`
  and `graph` (node count, load time and last reload, or the load error).
- Call log: every tool call adds one JSON line (tool, time, duration, outcome, answer size,
  argument names with sizes, time per step inside the server) to a per-computer log outside the
  workspace, rotated by size and age; argument values and secrets are never written. See
  [config.md](config.md#call-log-per-pc).
- Child processes (git in `workspace_check`, hooks) never inherit the server's stdin or
  stdout: in a stdio server those are the MCP channel.
- Autostart helpers print the OS command (Task Scheduler, launchd, systemd user unit), and `seogo setup --apply` runs it after a yes; seogo
  does not change system settings itself. On Windows the task is registered for the current
  user only (PowerShell `Register-ScheduledTask`, a logon trigger for that user, `Limited`
  run level), so no administrator rights are needed; a task that already has the name is kept.
  It starts `seogow.exe`, which runs seogo without a console window, in a job object that
  ends with seogow (stopping the task stops the server). Names, paths and the time reach
  the registration script only as base64, never as script text.

### 2.11 Git

`seogo commit [--dry-run]` (CLI, or the server's opt-in daily schedule): commits exactly the paths seogo changed since the last
commit point (from the audit log), built in a temporary index. It skips a file that was edited
by someone else afterwards (hash differs from the audit log), that had uncommitted changes before
seogo first wrote it, that someone changed between two seogo writes (one write's `before` is not
the previous write's `after`), or that has other content staged in the real index. What a person has
committed no longer counts: if HEAD has the content one of seogo's writes started from, and only
seogo wrote the file since, the file is committed, whatever was in it before. The commit is
made only if every blob `git add` produced is the blob of the content that was checked (with the
path's git filters) and nothing else in the whole repository differs from the HEAD it started
from (also outside a workspace that is a subfolder of the repository). The new commit must have
that HEAD as its parent. seogo finds its commit again by its tree: if another commit landed just
before it and seogo's commit is still the branch tip, the branch is put back (compare-and-swap)
and nothing is committed; a commit on top of seogo's is never taken off the branch (seogo's stays
and, if it was built on the wrong parent, the error says so). Afterwards the real index is reset only for paths
whose entry nobody changed meanwhile, checked and reset while seogo holds git's `index.lock`. It
refuses during merge/rebase or on a detached HEAD, and writes a message summarised from the audit
log. It never pushes.

`seogo sync [--dry-run] [--push [--yes]]` shares a workspace between computers through the branch's
upstream:

1. update the seogo block in `.gitattributes` (append-only logs — event logs and the resource
   registry — get `merge=union`, so lines appended on two computers both survive a merge) and commit
   it if it changed. The wiki log and index get it too, in a block of their own: 0.3.1 and older
   write the first block without them and leave the other one. A person's rule for one of these
   files (by its name, outside the blocks) counts instead;
2. `seogo commit` (which exports a sqlite memory store first);
3. fetch the upstream branch (no tags), take the writer lock, and commit what seogo wrote since
   step 2 (`committed_again`). Uncommitted changes that are left are a person's: they are never
   committed, stashed or changed, and are listed under `dirty` (new files also under
   `untracked`). If the remote has new commits and tracked files are changed, the sync stops
   here (`ok: false`), because a rebase needs a clean tree; if not, it goes on and the commits
   can be pushed. A file that differs from git only in its line ends (`core.autocrlf=true`) is
   not changed: there is nothing to commit;
4. if the upstream branch has new commits, put this computer's commits on top of them **in a copy** in
   the per-computer state folder (a `git worktree` without a branch and without the hooks of the person),
   run `check` there, and only then bring the workspace to that commit ([below](#how-the-folder-gets-to-another-commit)).
   On a conflict the files are listed and nothing was changed. If the result has errors this computer did
   not have before (an id created on two computers, the same event twice, broken memory files), nothing
   was changed either: they are listed under `new_errors`. Fix them on this computer (for an id created on
   two computers, give the one made here a new id), commit and sync again;
5. if there are commits to push, put the wiki log and index right and commit that if one changed
   (`wiki_commit`). A merge by lines can bring back the index line of a page that was moved or
   archived, so the index is made again from the pages git has. In the log it can bring back a line
   that one computer deleted, and make two of one that a move gave another link: those are taken out, and
   no line is added. The same commits give the same index on every computer, and a computer that has nothing
   to push makes no commit, so two computers do not answer each other without end. A file is left
   as it is when `[commit] paths` does not have it, an index also when seogo did not make it, and
   both while a person has uncommitted changes of Markdown or TOML files. The log is also left alone
   when the folder has it otherwise than git does (a filter), or when one of the two computers does not have
   a file of that name (it was renamed). When git cannot read one of the logs, nothing is pushed.
   Known limits: two equal log lines of two computers (one person, page and minute) become one. A sync that
   ended right after step 4, or that could not read a log, leaves the log as git merged it (the next one makes
   the index again, but does not look at the log). A page that is not in git is in the index after a
   wiki write and not after a sync: while there is one, each day with a wiki write can have one commit
   more, for the index;
6. run `check` on the folder. Errors that were there before do not stop step 4, but nothing is pushed
   while there are errors. As soon as anything uncommitted is in the workspace, new files too,
   the committed files are also checked alone (`commit_check`, in the per-computer state folder and
   without holding up writers), and only that result decides: an unfinished edit does not stop the
   push, and a commit that passes only together with uncommitted changes is not pushed. Limit:
   files git ignores do not count as uncommitted, so a commit that passes only thanks to such a
   file is pushed while nothing else is uncommitted, and stopped as soon as something is.

#### How the folder gets to another commit

git's own `rebase` and `reset` delete a file and write it again. Ended in the middle they leave files
that are partly new, a lock of the index and, for a moment, no `seogo.toml`. seogo does not run them in
the workspace. It goes only forward, and whoever comes next finishes:

1. The new contents are written to `.seogo/local/receive/`, as git would check them out here.
2. With the writer lock it looks once more: HEAD is the commit it began with, no tracked file has a
   change, no new file goes where another one is, and no program has one of the files open. Otherwise
   nothing is done. The files are read before git is asked, so a save at any moment is seen: by git, or in step 4.
3. The journal `.seogo/local/receive.json` says what goes where: the branch, both commits, and for each
   file its hash before and after. From here on there is no way back, and none is needed.
4. Each file is renamed into place, the deleted ones last. One that is not what was read in step 2 is a person's and stays. On Windows
   the file is held from the comparison to the rename, so nobody writes into it; an editor that saves by putting a new file in its place can still do so in that moment, and its text is lost. On Linux and macOS the two files take each other's place in one step, and
   what comes out is compared; a new file never replaces one. What is left: a file that is deleted, a file system that cannot do this (there a moment remains between the
   comparison and the rename), and a program that still writes into the file it opened before. Then the branch moves (`git update-ref`), git's
   index follows for these paths, and the journal goes.

Whoever takes the writer lock and finds the journal does the rest first, so nothing is ever written on top
of a half changed folder. A server does it before it reads the folder, and a command that only reads does it
when nobody else is writing. What a person did in between is theirs: a file that is neither the old nor the
new one stays, a remote-tracking branch that was fetched stays. When HEAD has the new commit already, with others on top, the rest is done.
When HEAD is another commit or another branch by then, nothing more is touched and nothing is written until a person has settled it; the error, `seogo doctor` and
`seogo check` say with which commands.

Symbolic links, submodules, files in `.seogo/local/` (seogo believes what is there), a file that becomes a folder, names that differ only in capitals, and
folders without all files of the repository (sparse checkout) are left to `git pull --rebase` by hand.

**Files that go out of git stay in the folder** when they belong to this computer: a `.gitignore` of the new
commit leaves them out, they are private memory, or they are registered with `local_only = true`. git itself deletes
them on every computer that gets the commit. The last text git had stays, unless this computer has a newer one. They are
named (`left`): git cannot say whether somebody took a file out of git or deleted it.

#### Receiving without a push

`seogo sync --receive` takes the same way, for a job that nobody watches. It fetches only the commit (neither the
remote-tracking branch nor `FETCH_HEAD` moves before the folder has it), never pushes, and refuses whatever a
person has to decide. Commits of seogo get a new id when they go on top of others; those of a person never
do without `seogo sync`. Which are seogo's is noted in `.seogo/local/own-commits.json` when they are made,
because a person can write the same message. A conflict and new errors are tried again only when one of the two commits or
the version of seogo is another one. **Commits that were taken out of the remote stay out.** The last commit of each upstream that was in the folder is kept in `receive-state.json`; with the reflog of the remote-tracking
branch it tells which commits of HEAD had been pushed. When the remote does not have one of them any more, neither `seogo sync` nor `--receive` goes on until a person has decided. The HTTP server starts it every so many minutes after
`seogo setup --receive`, when nobody has written or called a tool for two minutes.

`seogo commit` and `seogo sync` do nothing while a person has a merge, rebase, cherry-pick or
revert in progress (`in_progress`): a commit would end it.

A git hook can put files in seogo's commit that seogo did not mean to commit (`git add -A` in
`pre-commit`). seogo compares the commit with what it meant to commit. If there is more, the
command ends with exit code 1 and names the files; the commit is left as it is, and no later
`seogo sync` pushes it (`held_commits`), also after a rebase or when seogo was stopped before it
could look. `.seogo/local/held-commits.json` has the notes for this. The commit is free once these files
are taken out of it, or once a person has pushed it with `git push`. Without that file seogo
no longer knows about it: look at the seogo commits that are not pushed before you delete it.
git's index follows such a commit for the added files too, as after any `git commit`, except for
entries a person staged. Otherwise a new file would show as a staged deletion, and the person's next
`git commit` would delete it. Limit: when seogo was stopped right after the commit and a person
then took a file out of git's index again (`git rm --cached`, `git reset HEAD~1 -- <file>`) before the
next `seogo commit` or `seogo sync`, that looks the same as an index that did not follow, and the file
is put back in. Nothing is lost or pushed: the commit stays held and names the file.

When another git holds the index, it cannot follow seogo's commit, and the files look changed. They are noted
in `.seogo/local/index-behind.json` with the entry the index had; the next `seogo sync` lets it follow for these files,
where that entry is still the same. What is not noted is a person's: a file taken out of the index stays out.

When seogo was stopped around a `git commit`, the next `seogo commit` or `seogo sync` settles its
note with the writer lock held. If the commit exists (on any branch or in the reflog), it is compared as
above and git's index follows it, except for entries a person staged. If not, the note goes as soon
as HEAD has moved: until then a `git commit` with a slow hook that outlived its seogo can still make
the commit. seogo's commits have `seogo-<id>` in the reflog instead of `commit`, so that they are found
also when a hook changed the message; without a reflog they are found by the message.

A commit of seogo that is not pushed yet and deletes files which are still in the folder is not
pushed either (`deleted_but_there`, with the number of files and some names): what seogo deletes is gone from the folder too, so git made that
commit without its index. This needs no note. A person's own commits (`git rm --cached`), files git
ignores and files a later commit has again do not count.

A line of an event log or the resource registry that cannot be applied (bad JSON, an id
created twice, an op not allowed in the current state) is skipped and reported by `check`;
it does not stop the other tools. Numbered ids (`write.id_width`) are "largest + 1" and can
collide when two computers add a node before a sync: let one computer issue them, or use ULIDs.

Pushing is a separate, confirmed step: `--push` asks on the terminal (no terminal means no) or
takes `--yes`; it pushes the current branch to its upstream without force and without tags.
It pushes exactly the commit that was checked (`head`), and only while the same branch is checked
out and has it; commits made since then wait for the next sync. A push that fails is reported (`push.error`, exit code 1) and the commits stay on this computer. For an
unattended run see [scheduling](clients/scheduling.md#nightly-backup-commit-and-push).
Per-computer state stays out of git: `.seogo/local/` (audit log, commit position, runs of commit and sync, locks, journals,
approvals) is ignored, so each computer keeps its own audit history. Memory entries are one file each,
so two computers adding memories never touch the same file. A sqlite memory store travels as such files
too: step 2 exports it, and after step 4 the pulled files are taken into the database
([2.9](#sqlite-and-git-the-export-folder)). If it cannot be exported, the sync stops before it fetches.

Daily run, pick one: `[commit.schedule] enabled = true, at = "HH:MM"` (the HTTP server runs it,
logs `scheduled_commit` in the audit log, then runs the local `on_commit` hook), an OS scheduler (Task
Scheduler, cron, launchd templates in `adapters/os-scheduler/`), or a client's automation.

### <a id="212-setting-up-a-pc"></a>2.12 Setting up a computer

`.seogo/setup.toml` is committed with the workspace (the rest of `.seogo/` is tracked too; only
`.seogo/local/` is per-computer and ignored). It holds no secrets and no absolute paths:

| key | meaning |
|---|---|
| `schema_version`, `min_seogo` | format version (newer is refused) and the oldest seogo that works (an older one says so when it cannot read the settings) |
| `[server] port`, `autostart` | must match the workspace config; start the HTTP server at login |
| `rooms` | rooms that need a token on every computer |
| `[[clients]] name, check, register, optional` | argv lists; `check` exits 0 when done. Placeholders `{exe} {workspace} {name} {port} {time} {url}` (`{time}` = `schedule.commit_at`) (`{url}` carries the server token, is filled in only when the command runs and is never printed) |
| `[schedule] commit_at, runner` | daily `seogo commit`: `server` (`[commit.schedule]`), `os` (the OS task scheduler) or `command` (`check`/`register` argv, e.g. a client's automation) |
| `[[resources.tracking]] kind, ext, path, min_size, store` | first matching rule decides how a file is stored: `git` (default), `lfs` or `exclude` |
| `[resources.mirror] enabled` | copy excluded files through a per-computer mirror folder during `seogo sync` |

seogo knows no client by name: everything client-specific is an argv list in this file (examples
in `adapters/`) or an `adapters/*/adapter.toml` that is compiled into the program (`seogo setup --connect`). The workspace never
chooses what such an adapter writes or where: the choice is kept per computer in the config folder
([connections](config.md#connections)).

The panel of personas (`seogo setup --panel`, `src/panel.rs`) is code that the client runs as the user, so its files are part of the program and lie in the config folder,
never in the workspace: a pull must not change what runs here. They hold no token, address or name, ask for no right of the client but to start a process, and only
run the `seogo` that made them. seogo decides which chat a click goes to and what it says: it sends the first words that `speaker::called` takes for a call of exactly
that persona (what the ledger says they are called, else the whole name: a surname is never cut off), to the one open chat of the room, and nothing when there is not exactly one. The client's number that would turn the plugin on without a person is neither used nor shown.

- setup.toml arrives with a clone or a pull, so its commands are untrusted until a person looks
  at them: `seogo doctor` and the `seogo setup` plan never run them (nor the OS scheduler
  commands); they run only in `seogo setup --apply`, after the plan listed every command and a
  person confirmed. What `--apply` set up is recorded per computer
  (`.seogo/local/setup-state.json`, keyed by the exact commands); a changed command is a new
  step again, and `--recheck` checks recorded steps again.
- `seogo doctor` only looks: version, port, workspace check, the call log (folder, failed and slow calls in the last 24 hours), tokens present (never their values),
  clients, autostart and schedule as recorded on this computer, the managed `.gitignore`/`.gitattributes`
  blocks, excluded files that are committed anyway (read-only git), git-lfs hooks, registered
  resources missing on this computer, the mirror, and what a slow or stuck server left behind: queued
  memory entries, files `seogo commit` keeps leaving out, client-reported incidents
  ([server-outage.md](server-outage.md)).
- `seogo setup` prints the plan (`ok`, `would`, `skipped`, `manual`) and changes nothing; each
  command step lists its commands. `seogo setup --apply` asks on the terminal (or takes `--yes`, or the code of the plan with `--plan`)
  and then writes the managed blocks, creates missing tokens, runs each command step's check and,
  when it fails, its register commands, and runs `git lfs install --local` when rules use lfs.
- Storage rules become a generated block in `.gitignore` (excluded patterns; `!` re-includes for
  git/lfs rules that an exclude rule after them would otherwise catch; rules on kind or size list
  the matching files) and in `.gitattributes` (lfs lines next to the `merge=union` lines for
  append-only logs). Lines outside the blocks are never touched.
- `seogo mirror [--dry-run]` (and `seogo sync` when enabled) copies excluded files that the
  mirror lacks to it and files that only the mirror has back. It never deletes or overwrites; a
  file that differs on both sides is listed under `differ`. Files with the same size and time, and pairs
  that were compared before (`.seogo/local/mirror-seen.json`), are not read; `--compare` reads all. The folder is per computer: local config
  `[mirror] path`. The one thing it deletes are half copies of its own (`.<name>.<8 hex digits>.seogo-tmp`),
  a day after this computer first saw them and only when they have not grown: another computer may be writing one. How the
  last run ended is in `.seogo/local/mirror-last.json`, for `seogo doctor` and `seogo summary`; a sync whose
  mirror has an `error` ends with exit code 1, with `ok` still about the commits and the push.
- `local_only` of a resource kind says whether its files belong in git; the storage rules decide it. Where the
  two differ, `resource_register` and `seogo check` say so and `seogo commit` leaves the new file out. Nothing
  changes git's index for it. A registered file that belongs in git and that seogo did not write is in no audit entry:
  `seogo commit` finds it by the registry, and takes it only while its hash is the registered one.
- A photo that is [kept](config.md#keeping-a-photo) is read and converted before the write and without a lock, in a process of its own
  (the hidden command `convert-picture`) with a time limit, one at a time: a picture made to break a decoder breaks nothing else. JPEG and PNG
  are decoded strictly, and `image-webp` only gets the pixels: all of it is Rust. The webp of others is decoded only for a small copy (below), never to keep it. A PNG is made lossless too, and the
  smaller one is taken. The webp is decoded again and compared before it counts. It lies in
  `.seogo/local/incoming/` until the write renames it into its place, in the same transaction as the line of the registry; what a stopped
  seogo leaves there goes an hour later.
- A [pack](pack-format.md) comes from somebody else, so `src/pack` believes nothing in it. `check.rs` has one table of everything that is looked for and what follows from it when a pack
  goes out, comes in, or is a backup; the code that looks does not know who asks, and `tests/pack.rs` has a bad pack for every row. The zip reader is seogo's own (`zip.rs`; only
  *deflate* is a library) because it has to be strict and not able: the list and the files have to say the same and lie in one row without gaps, so that no other program sees other
  files. Sizes that are written there reserve no memory. All names are looked at before the first byte is unpacked, everything stays in memory, and nothing is run.
- The small picture of a persona (`src/faces.rs`, `convert-picture --side 160`) is made in such a process too, of a JPEG, a PNG or a webp that does not move. It is a square of at most 160 pixels: the middle of a wide picture, nearly the top
  of a high one, and never larger than the picture is. It lies in `.seogo/local/faces/`, by path, size and time of the portrait, so a changed portrait gets a new one. What cannot be made smaller (it is broken) is noted
  with an empty file, or in memory where none can be written, and tried again after an hour; a file over 64 MiB is passed over each time. The panel and the room card use the same ones; a card is never late or refused because of one that fails.
- An SVG (`src/svg.rs`, with `resvg` without its features: no fonts, no text, no decoders of pictures) is a program of somebody else and goes through that process too, with 5 seconds. It is read by a list of the elements and attributes that may be in it, so what
  nobody thought of is refused and not ignored; the library itself is told to open nothing. The pixels go the way of a PNG. The SVG is kept because a later change, e.g. another expression, begins with it; it is never shown, and a change of a name does not write into it.
- Somebody new (`src/newface.rs`) is a state file and not a conversation: every command writes `.seogo/local/newface/<n>/state.json` and computes the next step from it, so a new chat, a summary or another agent goes on at the same place. What is chosen, left out and registered is in it; the step is not, so it cannot be wrong. Fields that a later seogo
  adds are kept, and a file with a higher `v` is left alone. The guide has the texts of the steps, and one part for each way in which pictures come (`from`).
- Registering is one command instead of ten calls of the agent, because a model that is interrupted after the sixth does not know it. It has no rights of its own: it makes the calls of the tools, each with a request number out of a random key in the state, and notes the id after each. When it is killed between the two, `requests::came_of` says by the number
  whether it was written, whoever asks; when it was not, the number is free again, so another actor or a call without the code can go on. A picture is also found by its owner, kind and hash. A lock of its own, apart from the write lock, keeps two of them apart.
- Pictures of a program (`src/newface/agent.rs`) are a request in a file and a folder in which files appear. seogo starts nobody: how a request is handed over and waited for is text of the adapter, beside its list of agents, and the core names none of them (a test reads the list and looks). The request is made from the looks in the state alone, in English
  whatever the user speaks (`locales/picture-request.md`), and is whole in itself: each one starts a new agent, with the pictures that are there as references, so no conversation with the agent before has to be found again. Each has a folder of its own, so a file that comes late is not taken for another one.
- What came is looked up on the disk and not believed. What did not come has one of six reasons, and the state keeps only the reason and the end of a limit; what is missing is computed. A pause holds no step up, which is why somebody can be registered without an expression and get it a week later with the same two commands. The one reason that is tried again is the unknown one. A refusal is about the looks, so new looks end it and the agent is not kept from the next person.
- A request that is out comes before every step but the name, in every chat, and `register` and a second `ask` refuse until somebody has looked or the user does not want to wait (`cancelled`). Each request names who was asked. What comes late is taken as theirs, unless the user has chosen another way since; that seogo went over to drawing by itself is no choice, and then the face that is chosen decides who makes the rest.
- A file out of a request folder is `generated`, whatever the caller says, and no SVG is taken from there. Nothing out of the report of an agent is stored either: a reason is one of the six words, a time is read as a number, and a name with more than an ending after the dot is passed over.
- One set is of one kind, drawn here or made by one agent. That is a rule of `State::now`, which decides which picture counts, so it holds whatever way a picture came in; `add`, `ask` and `choose` refuse beforehand, to say so. There is no switch around it. Another kind begins with the face (the step `again`), and the text of a failure lists only the ways that are open at that moment.
- After a new face `register` archives what the folder has of the one before, and brings it back with that one. Else a room card would offer the smile of somebody else.
- The registration makes the small faces of the new person itself and may take its time. A room card gives a face three seconds, and one that is late there is left out for an hour; on a busy PC that was the first answer of somebody new.
- Somebody who is here already (`src/newface/there.rs`) is the same state with steps that are done: the person, and copies of the registered pictures, noted as registered. So there is one function for the next step, and a whole new set is the step `again` and a `register`. Every command reads the state through one function that brings it in line with the registry (`there::agree`): what was written and not noted, what somebody archived, how a picture was made. The copy is what makes the way back possible: the archive has the files, and the state knows which of them were a set (`was`). What is archived is only what has the file name that `newface` gives, or the same content as the portrait: the registry has no word for what a reference is for.
- A portrait of which nobody knows the maker is of a kind of its own (`other`). That `made = "generated"` stands in the registry is not enough, because two agents are two kinds and the name of the agent is only in the state of this computer.
- Pictures of the user's own (`src/newface/own.rs`) go with every face, but a face of their own is of the kind `other` too: nothing is made beside it before the user chose. What they show is for the agent to see; seogo measures pixels, with the limits in one table. The places are a list in the state and not only in the chat, so that the yes is one command, and a chat that breaks off before it has lost nothing and changed nothing.
- The one exception to "nothing is registered out of `.seogo`": a file that `seogo newface add` took in and that the state names. Else every picture would have to be copied into the folder first, where a sync or a commit could find it before the yes.
- The square of a face is part of the name of the small picture, so another one makes a new file, and a picture without one has the name that it always had. The note keeps the numbers as they were given; what rounding puts over the edge is moved into the picture when it is cut.
- An expression is a registered picture of the kind `expression`, and the list of them is what the card says: there is no setting for which ones somebody has. `ResourceKind::place` says where a file belongs when an owner has one at a time, for a portrait and for each expression; registering, bringing back, undo and reading a registry of two computers all ask it.
  The kind is known by its name and not by a value of `use`, because a seogo before 0.7.0 refuses a `seogo.toml` with a value that it does not know.
- The small pictures of somebody with expressions are a set with one hash, of the portrait and all expressions together (path, size, time, square), so any change gives all of them another name. The expression stands before the ending, `<whose>-<hash>.<expression>.webp`, so the card needs only the names and one sentence, and not a path for each. The line
  of the plain face stays ready to be copied. Somebody without expressions, and everybody where they are turned off, has the name from before.
- Turning expressions off is a comment in the same texts as for the faces, and not a setting: it goes to every computer with the text, a room can differ from the rules, 0.6.4 reads past it, and the words beside it tell a person and an agent of any version the same. Without one they are on, since somebody who registers expressions wants to see them. To archive the pictures
  would have been the only other way without a new setting, and would have lost the list.
- The pictures of a pack go through the same process (`convert-picture --clean`), which keeps nothing beside the picture. Of a webp only the form is checked; it is not decoded there, so
  one that is damaged inside its picture data is not noticed.
- What becomes of a pack in a folder is planned in one place (`pack/place.rs`, which writes nothing): numbers, lines, texts, pictures, and what the user has to say first. `pack/import.rs` puts that into a folder in use,
  as one transaction with the facts after it, like the memories of a change of a name; one record undoes both. `pack/new.rs` makes a new folder from it, beside its place, and then renames it. A note in the state folder,
  locked while somebody works, says which half-made folder may be removed by the next call.
- The second call of an import trusts nothing of the first: it opens and checks the pack again, and writes the bytes that it has checked itself. The code is made from the plan, so it is another one when the pack, the choices or
  the folder are not the same. Taking a pack in is no MCP tool: an agent runs the command, which a person can see, and the command goes to the running server through `POST /call`.
- An export fills a type that has no place for memories, rules, settings or tokens, so none can slip in. The finished file goes through the check of an import and a search for the texts of memories before it gets its name. A backup is another format on purpose, and
  its list with the hashes comes last, so a file that was cut off is never taken for a whole one. Both are written under another name and then renamed, and hold the write lock only while they copy the texts.
- A restore into a folder in use is an import with other rules: the same plan, the same transaction, the same record. A whole folder is only ever put in a new place.
- A pack from GitHub (`pack/github.rs`) is fetched with `curl` by the command, never by the server: the branches from the address that git itself asks, then the zip of one commit. No git is run, so no login of this computer is used.
- A video is kept the same way but copied as it is, a piece at a time, so its size does not matter to the memory; the write only renames it. The same holds for a
  file over 4 MiB of a kind that copies. seogo reads the head of a video (`media.rs`, no library) and never decodes one: a decoder would bring licences, patents and C code.
- What belongs to a registered file (`_parts` in its line: `preview`, and `source`, the SVG of a drawn picture) is no resource of its own, or it would be in every list, number and pick.
  Whoever asks for the paths of registered files asks `parts::paths_of`. `_from`, `_media`, `_parts`, `_made` and `_face` say with `of` which file they are about: an older seogo that replaces the file leaves them in the line, and they do not count then.
- A pack leaves the source of a picture out. Its format takes pictures and plain texts only, every import so far leaves an SVG out, and a comment or an id in an SVG may say what nobody meant to give away. A backup is for oneself and has it.
- Registered resources whose file is not on this computer say so: `exists: false` and a `note` in
  `resource_list`, `present: false` in `node_get`.

### 2.13 Files by path

`file_read` gives an agent a file, some lines of it, one section, its headings, or several files in one
call. It is for looking something up; a client's own tool still has to read a file before the client
edits it. It works only on the folders in `[files] roots`; by default none is open and the tool is not
listed ([config.md](config.md#files)).

Every call reads the disk and nothing is kept in memory: the operating system already keeps files that
were read, and answers from memory would have to be checked against the disk anyway. Several files are
read at the same time, which a hard disk serves many times faster than one after another.

A long file comes in parts, and for each part the file is read and searched for secrets again. For a large
file `lines` or `section` is the better way. The parts fit together only while the file does not change;
`modified` in the answer tells.

Paths are workspace-relative; links are not followed; a closed path gets the same answer whether or not
there is such a file, a folder or a link. Upper and lower case count as the system counts them, and composed and
decomposed characters (a name from a Mac) are the same, so neither opens a closed folder. Texts are UTF-8, or UTF-16 with a byte order mark, and come with `\n` newlines. A
line that looks like a secret (`settings.secret_builtin`, `secret_patterns`) is replaced by a note and
counted in `hidden_lines`. `file_find` does not match such a
line. This prevents accidents; it is no boundary against somebody who hides
a secret on purpose. The `types` of a role do not apply: an open folder is open to every
role that may read.

`file_find` is for finding everything: the text is taken exactly as written and not split into words
(`node_search` is the tool for a loose question), `total` counts all matching lines also when the answer
is cut, and files that were not looked at are named with the reason. Composed and decomposed characters
are the same. There is no index, so nothing can be missing from one: each call walks the open folders
and reads the files, eight at a time. A search stops after 10 seconds and says so (`incomplete`); the next call sees more files, so it starts
again from offset 0.

An answer never looks like "it is not there" when nobody looked: a `path` outside the open folders is refused with
their names, a `path` that no open file matches gets a `note`, and a root that is missing or a link is in `skipped`.
The words are the same for a closed place and one that does not exist. Links and closed names inside the open folders
are not mentioned.

### 2.14 Another name

`node_rename` ([config.md](config.md#changing-a-name)) changes all texts and moves in one transaction. Git does not have every photo, so other computers move theirs themselves:

- `.seogo/moves/` has one file for each change, in git: who it is about, the words, and for each folder its old and its new path with the paths of the registered files in it, and of every other file that did not go
  by the rule (the names of photos that nobody registered, or of all when git does not have the registry, are otherwise not written into git; `names_in_git` tells a person of those that are). The receiving computer takes the list first and the rule, which is the same code, for files that are not in it.
- A record is text from others. Its folder is moved when it lies where it lay and both names are of that node: its id, or a name, folder or slug that the event log gave it, or that a change had which this computer made or followed (`.seogo/local/moves-names.json`), but not what the record says. Each file is
  checked against the memories, `[write] protected`, the registry and the audit log, on its way out and in. The answer names the folders, and each time what was refused.
- Every folder that somebody had by any of these records is an old one, and the ledger says which is theirs now. So two computers that gave one persona two names end in the same place once a person settled the ledger.
- A move there is one step and replaces nothing. A folder that is somebody else's by now is left alone, said, and looked at again; the change is not marked as done. That is also why a folder without a number cannot be swapped or handed over at once.
- A chat hears of changes together: the ones that nobody was told of yet, in one message with the last name.

Known limits:

- When seogo is ended just after it told a chat and before it noted that, the chat hears it once more.
- A given name that is a word too ("Bada", the sea) is changed in the texts of whoever has it, also where the word is meant. The preview shows each line.
- A link that writes the letters of a file name as `%EC%9C%A4` gets the new folder and keeps the old file name.
- Grants in `seogo.toml` go by the name of a room. When both the old and the new name are in them, the room has those of the new name from then on. A token belongs to one room, so nobody else gets a right by it.

Known limits of photos and videos:

- A place that is written as text in a webp or GIF (a city, a caption) is not taken for a place; only coordinates are.
- A picture whose lines are green and black in turn is refused, as its copy looks too different. Nothing is lost.
- The preview of a video that was taken out can be registered as a picture of its own when its folder is registered again.
- Two computers that keep the same photo before they sync make two lines for one file.

## 3. Context layer

**bundle(name, target, people?, include?)** returns one Markdown text with everything a
session needs, defined in config:

- a target node (e.g. a room) and its main doc;
- members reached through relations (`members = ["<-in_room"]`) or all nodes of a type,
  filtered (`member_where`), optionally picked by the caller (`pick = true` + `people`);
- per-member docs in order, optional docs on request, active memories;
- rule sections (`sections` nodes) to prepend;
- rules and member docs that are only named, with one line and the call that reads them
  (`rules_on_demand`, `docs_on_demand`), to keep the text small. Leaving them out of the bundle
  would do that too, but then nothing tells the agent that they exist; a list kept by hand in a
  rule goes stale when a section is renamed;
- its size by part (`seogo bundle --size`, `mode="size"`) and a warning over `warn_bytes`;
- validation: `require_docs`, `min_members`, `count_pattern`, `consistent_with` (the members
  listed in a file must equal the members computed from the source of truth; otherwise the
  bundle fails with "regenerate needed" instead of serving stale context);
- exact output templates (`intro`, `item_heading`, `doc_heading`, `footer`) so a bundle can
  reproduce an existing script's output byte for byte.

Cases inside a bundle are chosen by a filter on the target (`when`), so one bundle name can
serve different kinds of rooms.

## 4. Persona layer

Personas are first-class, but their shape is still configuration (a preset ships a default).

| concept | generic definition |
|---|---|
| identity | docs named in the preset (e.g. `IDENTITY.md`), fields from frontmatter/regex |
| personality and voice | docs (e.g. `SOUL.md`); optional extracted fields (language, emoji) |
| memory | memory store entries owned by the persona; legacy memory docs readable during migration |
| membership | groups (team, room, class) via relations; leads and reports-to via filters |
| relations | any configured relation: teammates, advisors; authored wiki pages are (planned) |
| resources | registered files (avatar, photos, attachments) with hash, size, type, description |
| state | `active`, `dormant`, `left`, `returned` - mapped from event-log ops or a status field |
| templates | files rendered on create (`{id}`, `{name}`, ...) |

Persona and resource tools are listed in section 6.

For event-sourced persona types, create, update, end, restore, suspend and resume append the configured ops
(`hire`/`change`/`leave`/`rehire` in a typical roster) instead of editing records.
(planned) Cascading updates of generated views (marker blocks rendered from a row template)
inside the same transaction; today generated views are rebuilt by the workspace's own scripts.

## 5. Wiki layer

An LLM-maintained Markdown wiki: raw sources -> curated, interlinked pages -> index.

| part | design |
|---|---|
| raw sources | `wiki_ingest(title, text, source_url?)` stores the original under `raw/` unchanged, with the source, hash and date in frontmatter. Raw files are never edited. (planned) ingest from a file path |
| pages | `<page_dir>/[<dir>/]<slug>.md` with frontmatter (`title`, `updated`, plus any keys given to `wiki_page_create`'s `frontmatter`, e.g. `kind`, `authors`) |
| areas | `[[wiki.areas]]` give a folder its own `read_only`, `page_dir`, `lint_unsourced` and `stale_days`; a page follows the area with the longest path that contains it, else `[wiki]` |
| safe edits | `wiki_page_update` takes `expect_sha` (the `sha256` from `wiki_page_get`) and refuses a page that changed since; `body_only` keeps the front matter; `updated` is set to today unless `refresh_updated = false` |
| links | `[[Page title]]` or `[[slug]]`, resolved by title/alias; backlinks are computed |
| moves | `wiki_page_move` moves a page to another folder (or file name) and rewrites the links that reach it; the audit entry names both paths and `wiki_history` follows it back |
| index | `wiki/index.md` regenerated on every page write (title, one-line summary, tags) |
| log | `wiki/log.md` appended on every write: `- 2026-01-02 08:19 update [Title](path) (who)`, the time by `settings.utc_offset_hours`. Older lines have only the date. For people: the form can change, and after a sync the lines need not be in order of time |
| history | audit log + git; `wiki_history(page)` lists entries with before/after hashes |
| lint | broken links, orphan pages, stale pages (frontmatter `updated`, or the file time, older than `stale_days`), claims without sources (sentences or bullets in sections marked as claims without a `[^src]` footnote), contradiction candidates (same subject with differing numbers/dates across pages) |

Wiki tools are listed in section 6; search and related are the core node tools.

(planned) Personas and the wiki share the graph: pages record `authors` (persona ids) -> relation
`authored`; memory entries can cite pages (`source = wiki:<slug>`) -> relation `cites`; pages can
link to personas with `[[persona name]]`. Today pages link to pages only (`links_to`).

## 6. Tool summary

The server's tool list (`tools/list`) is the source of truth; `tests/mcp.rs` checks that this
table names exactly the same tools. Conventions: the target is `id`, several targets `ids`, a
body `text`. Every write tool also takes `dry_run`, `diff` (full diffs in a dry run; default is a
summary per file), `confirm`, `room`, `room_token`, `actor` and `request_id`
([one write per number](write-guarantees.md#one-write-per-request-number)). List answers take `limit`,
`offset` and `max_bytes` and add `truncated` and `next` when cut. `limit` is 1 to 1000 (0 is refused: it would
never move on); the first item of a page is always returned, with `item_over_max_bytes` when it alone is over `max_bytes`.
Unknown arguments are refused.
Errors are tool results with `isError: true` and the text `{"error": {"code", "message",
"hint"}}`, also for arguments that do not fit the schema and for a connection's bound identity.
An `ambiguous` error from a read lookup also carries `candidates` (2.4).
Only a tool that does not exist or is not listed for the connection is a JSON-RPC error
(`-32602`); its `data` is the same object. Tools for parts that are not configured,
or writes the connection's room may not do, are not listed.

| tool | args | returns | writes |
|---|---|---|---|
| `workspace_ping` | - | `ok`, version, time, and `prepare` in a workspace with personas; loads nothing (liveness check, [server-outage.md](server-outage.md)) | |
| `workspace_types` | - | types, counts, fields, relations, bundles; with personas also `prepare` and `rooms` | |
| `workspace_check` | - | errors and warnings; with personas also `prepare` | |
| `workspace_guide` | `topic?, lang?` | how to set the workspace up in a conversation, as text: what is there and what comes next, or one topic; the same as `seogo guide` | |
| `workspace_flush` | - | puts answered writes that wait into the files: `ok`, `saved`, `left`, `conflicts`. Listed only where the server [answers writes first](write-guarantees.md#writes-that-are-answered-first) | yes |
| `write_resolve` | `op?, keep? (person, seogo, text), text?` | answered writes that were kept aside because someone else changed the same lines: the list, the texts of one, or how it was settled. Listed where the server answers writes first, or when there is one | yes, with `keep` |
| `workspace_undo` | `id?` | undoes the write with that `request_id` by a new write, or says why it cannot; without `id` the last writes of the room and whether each can be undone ([undoing a write](write-guarantees.md#undoing-a-write)) | yes, with `id` |
| `node_get` | `id` or `ids` or `type`+`filter`, `fields?`, `docs?`, `limit?`, `offset?`, `max_bytes?` | one node (docs cut at `max_bytes`, `offset` reads on) or a list; an ambiguous `id` or `ids` entry is an `ambiguous` error with candidates (2.4) | |
| `node_search` | `text, type?, filter?, limit?, offset?, max_bytes?` | nodes with passages; of registered files only their number, unless `type` names them | |
| `node_related` | `id, type?, relation?, depth?, related_type?, limit?, offset?, max_bytes?` | connected nodes with relation, direction, depth and `via`/`via_type`; `related_type` keeps only nodes of that type (the walk still passes through others) | |
| `context_bundle` | `name, id, for?, ids?, pick?, have?, include?, mode? (full, toc or size), recent_memories?, offset?, max_bytes?` | Markdown in parts (default 40000 bytes), or a table of contents | |
| `file_find` | `path?, text?, regex?, context?, limit?, offset?, max_bytes?` | files in the open folders (2.13) by name, or the lines with a text; `total`, `files_scanned` and what was skipped | |
| `file_read` | `paths, lines? or section? or toc?, offset?, max_bytes?` | texts of files in the open folders (2.13); what is no text by its absolute path | |
| `memory_add` | `id (owner), text, tags?, date?, expires?` | entry and resolved owner | yes |
| `memory_update` | `id, text` | new entry + archived old (append mode) | yes |
| `memory_forget` | `id, reason, purge?` | archived entry; with `purge` an entry of a [private owner](config.md#private-memory) is deleted for good, after a confirmation | yes |
| `memory_list` | `id? (owner), status?, tag?, since?, limit?, offset?, max_bytes?` | entries | |
| `memory_search` | `text, id? (owner), include_archived?, limit?, offset?, max_bytes?` | entries that hold every word; when there are none, similar ones with `similar: true` and a `note` | |
| `node_create` | `type, fields, docs?` | new id, changed files | yes |
| `node_update` | `id, type?, fields?, docs?, replace?` | changed files, resolved target | yes |
| `node_rename` | `changes (id, type?, name?, slug?, words?, fields?), choose?, skip?, past?, scope?, old_pcs?, offset?` | what would change and a code, always; then changed files, memories, what is left | yes |
| `node_end` | `id, type?, reason, purge?` | archived (default) or purged | yes |
| `node_restore` | `id, type?, fields?` | reopened | yes |
| `workspace_keeper` | `id` | another keeper (`[persona] keeper`) | yes |
| `node_suspend` | `id, type?, reason?` | dormant | yes |
| `node_resume` | `id, type?, reason?` | active again | yes |
| `resource_register` | `id (owner), kind, path (also a folder or a pattern), source or from (a catalog), text? (description), checked?, fields?, name?, pictures? (up to 20), media?, preview?` | metadata; for many files how many, how many are left and what was skipped | yes |
| `resource_update` | `id or ids, text? (description), add?, checked?, expect_sha?, fields?, status? ("active"), replace_with?, preview?` | metadata | yes |
| `resource_delete` | `id, reason, purge?` | archived or purged | yes |
| `resource_list` | `id? (owner), kind? (or a catalog), where?, text?, describe? (with kind), history?, pick?, status?, limit?, offset?, max_bytes?` | metadata, absolute path, whether the file is on this computer, which pictures to look at first | |
| `wiki_page_get` | `id, offset?, max_bytes?` | page with links, backlinks, `sha256`, `area`, `read_only` | |
| `wiki_page_list` | `prefix?, limit?, offset?, max_bytes?` | pages | |
| `wiki_lint` | `limit?` | findings per category | |
| `wiki_history` | `id` | changes seogo made | |
| `wiki_ingest` | `title, text, source_url?` | raw file written | yes |
| `wiki_page_create` | `title, text, slug?, area?, dir?, frontmatter?` | page, index and log written | yes |
| `wiki_page_update` | `id, text, expect_sha?, body_only?, refresh_updated?` | page written | yes |
| `wiki_page_archive` | `id, reason` | page archived, index and log updated | yes |
| `wiki_page_move` | `id, dir?, area?, slug?, expect_sha?` | page moved, links to it rewritten, index and log updated | yes |

Write targets resolve only by exact id or registered alias; reads also accept partial names (2.4);
an ambiguous target is an error with candidates. A connection can be bound to a room (headers `X-Seogo-Room` and
`X-Seogo-Room-Token`, or `?room_token=` in the MCP URL); write tools then fill in `room` and
`room_token` and refuse different values. The token travels in the conversation: it prevents
mistakes and is not a security boundary.

CLI: `seogo call <tool> --json '{...}'` runs any tool: the running server does it, or, without one
(or with `--direct`), the command itself through the same MCP path. Answers and exit codes are the
same. Through a server the local config's `[hooks] on_change` runs after a write; on its own the
command runs no hooks.

## 7. Repository hygiene

- License: MIT OR Apache-2.0.
- Tests use small fake fixtures only. Comparisons against a real workspace live in a separate
  test that is disabled unless an environment variable points at that workspace.
- A leak check (local paths, tokens, e-mail addresses, non-fixture non-English text, and an
  optional private deny-list file) runs in CI and before every commit.
- CI builds and tests on Windows and Linux. macOS is off for now; releases still
  build for it, without running the tests there.

## 8. Clients and dependency map

Clients connect over MCP (HTTP or stdio) or use the CLI. Each adapter (`adapters/<client>/`,
guide in `docs/clients/`) covers the same four things: connect, session-start injection,
identity (room/session), scheduling. The table shows how it is built;
[docs/clients](clients/README.md#what-was-tested) says what was tested with which client.

| Feature | Core | Generic mechanism | Orca adapter | Other adapters | Built to work without Orca? |
|---|---|---|---|---|---|
| Read tools, search, bundle | MCP tools | `seogo bundle` CLI | `orca bot tools add <url>` | MCP config per client | yes |
| Session-start context | bundle | `seogo bundle` in any hook or instruction | rule in AGENTS.md / room file (no hook) | Claude Code `SessionStart` hook; AGENTS.md, GEMINI.md, rules files | yes |
| Room / session identity | `room`, `room_token`, `actor` arguments | `.seogo/client.toml` + room token file, `seogo token --room` | room name = chat title, token read via `seogo token --room` | `.seogo/client.toml`, `--with-room-token` | yes |
| Write permissions | roles, room grants, confirmation gates | `[permissions]` | same | same | yes |
| Memory | memory tools, two backends | `seogo import/export/migrate`, `memory review` | weekly review in an automation | OS scheduler or by hand | yes |
| Daily commit | `seogo commit` | `[commit.schedule]`, OS scheduler | Orca automation (schedule off) | Task Scheduler, cron, launchd | yes |
| Notifications | — | local config `[hooks] on_commit`, `on_change` (argv) | automation posts the result to a chat | any command (notify-send, mail script) | yes |
| Personas beside the chats | `seogo panel` | `[panel]` of an adapter: how plugins are listed and loaded, and a message sent | plugin in the right sidebar (`seogo setup --panel`) | none has a place for it | no, only in Orca |
| Autostart | — | `seogo setup --apply` registers it; `seogo service install` prints it | same (systemd user unit) | same (not tested) | yes |
| Protected folders | `settings.protected_paths` | config | lists the client's own state folders | same | yes |

The CI job runs with no agent client on `PATH` and fails if one is found.

