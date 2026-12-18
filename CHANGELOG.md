# Changelog

All notable changes. Versions follow [docs/compatibility.md](docs/compatibility.md).

## Unreleased (0.1.0)

First public version.

### Changed before the first release (third review)

- `[permissions] confirm` uses the tool names (`node_update:replace`,
  `node_end`, `node_end:purge`, `wiki_page_create`, ...); the old names
  still work and `seogo check` warns. Unknown gates, approval modes,
  groups and roles, bad `secret_patterns` and bundle `wrap` loops are
  config errors.
- Approval codes stay the same between the dry run and the real call when
  the event log records times and event ids.
- `seogo commit` rolls back a crashed transaction first; `seogo sync`
  never commits a person's edit of `.gitignore`/`.gitattributes` and
  builds its block commit in a temporary index.
- Memory lock files live in a `.locks` folder that git ignores by itself;
  memory audit entries carry the hashes before the write; Markdown
  multi-file writes and migrations are all or nothing.
- `seogo memory add --room-token` (or `SEOGO_ROOM_TOKEN`).
- Copy resources never read from protected paths; a `--config` file inside
  the workspace is protected under any spelling; device names and names
  ending in a dot or space are refused.
- Storage rules: a git rule inside an excluded folder, a git rule before an
  lfs rule and extensions in any case now behave as the rules say; the scan
  skips `[settings] exclude` folders that no rule names.
- Read tools use the role of the room a connection is bound to (a role's
  `types` limit only its writes, as documented); the memory
  service is rebuilt when any `[memory]` setting or the time zone changes;
  `workspace_types` lists the memory owner relation (`about`).
- Person fields and documents are refused when they look like a secret;
  the built-in patterns also cover Anthropic, Slack, Google API, GitLab,
  JWT and bearer tokens.
- HTTP: a request with an `Origin` other than this server's loopback
  address is refused (403); the `Bearer` scheme is case-insensitive;
  `/health` and `/bundle` run off the async threads.
- `seogo init`: the `full` preset without rooms can write; the wiki preset
  refuses a memory store instead of writing a config that cannot work.
- Large answers in parts always advance, also inside multibyte text.
- `schema_version = 0` is refused in the local config and setup.toml.
- Autostart tasks are named `seogo-<folder>-<hash>` so two workspaces with
  the same folder name do not share one; `seogo service` quotes paths for
  systemd and escapes them for launchd.
- install.ps1 moves a running `seogo.exe` aside before replacing it;
  install.sh looks up the checksum by exact file name.
- `scripts/leakcheck.py --history` also scans the lines every commit added.

### Added

- MCP server over plain files (Streamable HTTP on 127.0.0.1 and stdio):
  graph of nodes from files, folders, JSONL records and append-only event
  logs; relations; checks; context bundles; search; LLM wiki tools.
- Tools: `workspace_types`, `workspace_check`, `node_get`, `node_query`,
  `node_search`, `node_related`, `context_bundle`, `memory_*`, `node_create`,
  `node_update` (`replace=true`), `node_end`, `node_restore`, `node_suspend`,
  `node_resume`, `resource_*`, `wiki_*`. Targets are `id`, bodies `text`,
  lists `ids`; unknown arguments are errors; errors are structured
  (`{"error": {code, message, hint}}`); large answers come in parts.
- Writes: room permissions with tokens bound per connection (headers, then
  the connection URL, then arguments; a mismatch is refused), exact targets
  (id or alias) with candidates on failure, an event field schema,
  protected paths, a transaction journal with recovery
  ([docs/write-guarantees.md](docs/write-guarantees.md)), human approval for
  gated operations (`seogo approve`).
- Memory store: Markdown (one file per entry, versioned frontmatter) or
  SQLite; `seogo migrate`, `import`, `export`, `memory upgrade`.
- Event logs: event ids, recorded time, replay in (date, recorded, id)
  order, effective dates for writes, ULID ids.
- `seogo commit` (only seogo's own changes), `seogo sync` (commit, rebase,
  check; confirmed push, never tags), managed `.gitattributes` /
  `.gitignore` blocks.
- `.seogo/setup.toml`, `seogo setup` (plan, then `--apply`), `seogo doctor`,
  storage rules for heavy files (git, lfs, exclude), `seogo mirror`. The
  commands in setup.toml run only in `seogo setup --apply` after
  confirmation; `doctor` and the plan never run them.
- Per-PC local config for hooks and the mirror folder; repository hooks are
  ignored.
- CLI on clap; `seogo call <tool> --json ARGS`; `seogo check` always prints
  JSON.
- CI: fmt, clippy `-D warnings`, tests on Linux/macOS/Windows without any
  agent client on PATH, MSRV, cargo-deny, leak check; release builds with
  checksums and build provenance attestations.

### Known limitations

- Every call checks the workspace's file times to see whether the graph is
  stale; very large workspaces pay for this walk on each call.
- The SQLite memory store loads the entries it filters in memory; search
  on terms shorter than three characters falls back to a scan.
- A crash in the middle of a Markdown memory write or migration is not
  recovered by itself; the staged `.*.tmp<pid>` files show it
  ([docs/write-guarantees.md](docs/write-guarantees.md)).
- Wiki contradiction candidates are not scoped by folder, and pages without
  an `updated` date use the file time for staleness.
- The scheduled commit (`[commit.schedule]`) stops with the process, not
  on a shutdown signal.
- Linux release builds link glibc dynamically.

See [docs/ROADMAP.md](docs/ROADMAP.md) for what is planned.
