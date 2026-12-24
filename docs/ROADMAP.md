# Roadmap

Planned work after the first release. Nothing here is a promise of a date;
the public API and data formats in [compatibility.md](compatibility.md) do
not change without a version bump.

## 0.2: structure and diagnostics

- Split the large modules (`server`, `graph`, `config`, `write`, `setup`)
  and narrow the library's public modules to what other crates need.
- Typed errors (`thiserror`) inside the crate; the structured MCP errors
  stay as they are.
- Rotating file logs (`tracing`) next to the local state, with the last
  error shown in `/health`.
- `schedule::start` stops on the server's shutdown signal.

## Performance

- Debounce the stale check (file times) instead of walking on every call;
  optional file watching.
- Push memory filters down into SQLite queries; FTS for two-character
  Korean/CJK terms (n-gram index) instead of a scan.
- Keep one lowercase copy of a document only when search needs it.
- Compile check patterns (`CheckDef::Pattern`) once per config load.

## Wiki

- Scope contradiction candidates by folder or tag; use only the
  `updated` frontmatter (not file times) for stale pages when asked.
- `wiki_ingest` from a file path; `authored` and `cites` relations between
  pages, personas and memory entries ([DESIGN.md](DESIGN.md) section 5).
- Cascading updates of generated views inside a write transaction
  ([DESIGN.md](DESIGN.md) section 4).

## Errors and protocol

- Error kinds decided where the error happens (an enum), instead of from
  the message text.
- Smaller `tools/list`: leave `room` and `room_token` out of the schemas on
  a connection bound to a room; one shared description of the common write
  arguments.

## Multi-PC and Windows

- Find `.cmd`/`.bat` programs through `PATHEXT` for setup commands and
  hooks.
- A `seogo doctor` warning when numbered ids are used on more than one PC.
- Quote path rules with spaces in `.gitattributes`.
- Daily schedule windows across midnight, with a retry after a failed run.
- `seogo call` with the local hooks when no server runs.

## Data and audit

- A separate `memory_write` group (add only) next to `memory` (add, update,
  forget), so ordinary rooms can record without archiving.
- `seogo commit` also takes registered files of a kind with `local_only = false`
  that seogo did not write. Today a person adds them with `git add`.
- The guide for pictures: say at the start when the room may not use the
  resource tools, name more than 12 files of a folder, and say apart that git
  did not answer.
- Large single list items: return a summary with a follow-up argument
  instead of the whole item.
- Hold the write lock across `git reset` in `seogo commit` through a git
  index lock, closing the last window for a concurrent `git add`.
- Interoperability tests with several real MCP clients (session resume,
  large streams).

- Audit entries for the SQLite memory store; audit log rotation; a cancel
  mark for an audit entry whose transaction never reached `committing`.
- Unicode normalisation (NFC) in search and names; IANA time zones next to
  `utc_offset_hours`.
- `seogo check` warns about `.*.tmp<pid>` files a crashed Markdown memory
  write left.

## Packaging

- Static Linux builds (musl) next to the glibc builds.
- Pin the CI workflow's actions to commit SHAs as well (the release
  workflow already is), with an update bot.
- Follow the install steps on clean machines after the first tag (see
  CONTRIBUTING).
- Recover a Markdown memory write or migration interrupted by a crash.
