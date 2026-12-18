# Changelog

All notable changes. Versions follow [docs/compatibility.md](docs/compatibility.md).

## Unreleased (0.1.0)

First public version.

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
