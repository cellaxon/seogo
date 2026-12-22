# seogo

**English** | [한국어](README.ko.md)

**seogo is a shared library for a team of AI agents: it keeps rules, personas, memory and research as plain files and serves them, so every session starts from the same context and leaves behind what it learned.**

> Status: pre-release (0.2). Interfaces may still change.

## Quick start

**1. Install** (no admin rights; checksums are verified)

```sh
# macOS / Linux
curl -fsSL https://github.com/cellaxon/seogo/releases/latest/download/install.sh | sh
```

```powershell
# Windows
irm https://github.com/cellaxon/seogo/releases/latest/download/install.ps1 | iex
```

Or build from source: `cargo install --locked --path .`

Release files carry GitHub build attestations: `gh attestation verify <file> --repo github.com/cellaxon/seogo`.
The installers check the binary against `SHA256SUMS`; to check the installer
itself first, download it and verify it before running it:

```sh
curl -fsSLO https://github.com/cellaxon/seogo/releases/latest/download/install.sh
gh attestation verify install.sh --repo github.com/cellaxon/seogo && sh install.sh
```

**2. Describe your folder** (asks a few questions, writes `seogo.toml`; read-only by default)

```sh
cd my-notes
seogo init
seogo check                       # loads everything and runs the checks
```

**3. Serve** — pick one

* Shared HTTP server (one per workspace, many clients):

  ```sh
  seogo serve --http              # 127.0.0.1 only
  seogo token                     # prints http://127.0.0.1:47821/mcp/<token>
  seogo service install           # prints the command that starts it at login
  ```

* stdio (the client starts seogo itself): `seogo --workspace <folder> serve`

The client examples below read the token from `SEOGO_TOKEN`. Set it in the
shell that starts the client (only the part after `/mcp/`; it is a secret, so
keep it out of files you commit and out of shared shell history):

```sh
export SEOGO_TOKEN="$(seogo token | sed 's#.*/mcp/##')"           # macOS / Linux
```

```powershell
$env:SEOGO_TOKEN = (seogo token) -replace '.*/mcp/', ''          # Windows (this session)
```

**4. Connect a client** — Claude Code, Codex, Gemini CLI, Antigravity, Cursor,
VS Code, Claude Desktop, Orca: see [docs/clients](docs/clients/README.md) and the
templates in [adapters/](adapters/). For example, Claude Code over HTTP:

```sh
claude mcp add --scope project --transport http seogo "http://127.0.0.1:47821/mcp/\${SEOGO_TOKEN}"
```

Any client can also get the session context without MCP: `seogo bundle` prints
it (from the running server, or straight from the files) — ideal for a
session-start hook. A project's room and workspace go in
[`.seogo/client.toml`](docs/clients/client-toml.md).

**5. Tell the agents** — add `[agents]` to `.seogo/setup.toml` and run
`seogo setup --apply`: the workspace's `AGENTS.md` gets seogo's rules for every
agent (preparing a room, tools and write rights, approvals, server failures,
memory), and later versions update the sections nobody edited. `seogo doctor`
flags tool names that changed. See [docs/agents-md.md](docs/agents-md.md).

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
  unsourced claims and contradictions. Per-folder areas make a folder read-only or give it its
  own lint rules; page edits can check a content hash so a concurrent edit is never overwritten.
- **Memory store** — dated one-line facts owned by personas, auto-recorded and periodically
  consolidated. Two interchangeable backends: Markdown (git-reviewable) or SQLite (FTS5), with
  lossless migration in both directions. A SQLite store travels through git too: `seogo commit`
  and `seogo sync` export it as entry files, and a clone rebuilds the database from them. The first commit
  puts every entry into git; ignore the export folder in `.gitignore` to keep memory out.
- **Search and relations** — full-text search, aliases, `node_related` traversal, structured filters.
- **Safe writes** — read-only by default; dry runs with diffs, allow-lists, atomic multi-file
  transactions, conflict detection, audit log, archive instead of delete.
- **Configuration, not code** — node types, folder layout, relations, checks, bundles and
  templates are defined in `seogo.toml`.
- **Local and private** — one shared server per workspace on `127.0.0.1` (Streamable HTTP) or
  stdio; no outbound network. Git runs only in `seogo commit` (by hand, from an OS scheduler,
  or from the opt-in built-in daily schedule) and `seogo sync` (by hand; pushes only when
  confirmed, never tags); notification hooks are opt-in commands
  from a per-PC file outside the workspace, never from the repository.
- **Client-neutral** — the core knows no client; integrations are templates in `adapters/`.

## Commands

```
seogo [--workspace DIR] [--config FILE] <command>
  serve [--http|--stdio] [--port N] [--direct]   status   token [--room NAME]   check
  bundle [name] [target] [--room R] [--format markdown|json] [--direct] [--size]
  get <id>   search <text>   aliases
  import [--dry-run]   export --to <b:path>   migrate --from <b:path> --to <b:path> [--merge|--force] [--dry-run]
  memory add|list|search|review|upgrade   commit [--dry-run]   sync [--dry-run] [--push [--yes]]
  setup [--apply [--yes]] [--recheck]   doctor   mirror [--dry-run]
  approve <code>   call <tool> --json ARGS [--direct]   init   service install|uninstall
```

Design: [docs/DESIGN.md](docs/DESIGN.md). Configuration reference: [docs/config.md](docs/config.md).
Examples: [examples/](examples/). Compatibility (0.x) and MSRV: [docs/compatibility.md](docs/compatibility.md). Upgrading from 0.1: [docs/upgrade-0.2.md](docs/upgrade-0.2.md). Replacing a running server and going back: [docs/release-checklist.md](docs/release-checklist.md). Planned work: [docs/ROADMAP.md](docs/ROADMAP.md).
Changes: [CHANGELOG.md](CHANGELOG.md).

## License

Copyright (c) 2026 CELLAXON Inc. and seogo contributors.

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion
in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above,
without any additional terms or conditions.
