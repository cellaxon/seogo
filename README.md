# seogo

**A general-purpose context server, multi-persona manager and LLM wiki over plain files — served to agents over MCP.**

> Status: design draft. See [docs/DESIGN.md](docs/DESIGN.md). Not ready for use yet.

seogo loads a folder of Markdown, JSONL, TOML and YAML files into an in-memory graph and lets
agents fetch exactly the context they need in one call. The files stay the source of truth.

## What it does

- **Context bundles** — one tool call returns everything a session needs: the rules of a room,
  its active members, their persona docs and recent memories, validated against the source of
  truth so stale context is refused instead of served.
- **Multi-persona management** — personas with identity, voice, memory, groups, relations,
  resources and lifecycle states (active, dormant, left, returned); roster changes as an
  append-only event log; templates for new personas; batch lookups.
- **LLM wiki** — ingest raw sources, let the model write interlinked pages with `[[links]]`,
  keep an index and a log automatically, and lint for broken links, orphans, stale pages,
  unsourced claims and contradictions.
- **Memory store** — dated one-line facts owned by personas, auto-recorded and periodically
  consolidated. Two interchangeable backends: Markdown (git-reviewable) or SQLite (FTS5), with
  lossless migration in both directions.
- **Search and relations** — full-text search, aliases, `related` traversal, structured filters.
- **Safe writes** — read-only by default; dry runs with diffs, allow-lists, atomic multi-file
  transactions, conflict detection, audit log, archive instead of delete.
- **Configuration, not code** — node types, folder layout, relations, checks, bundles and
  templates are defined in `seogo.toml`.
- **Local and private** — one shared server per machine on `127.0.0.1` (Streamable HTTP) or
  stdio; no shell, no network, no git inside the server. `seogo commit` is a separate command.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion
in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above,
without any additional terms or conditions.
