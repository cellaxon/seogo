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

## Packaging

- Static Linux builds (musl) next to the glibc builds.
- Recover a Markdown memory write or migration interrupted by a crash.
