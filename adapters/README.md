# Client adapters

The seogo core (crate, MCP server, CLI) knows nothing about any client. Each
folder here shows how one client connects, as templates you copy into a
project. That is how the code is arranged, not a promise that each tool was tested: seogo is built for Orca, and
[docs/clients](../docs/clients/README.md#what-was-tested) says how far the others were tried. Every adapter answers the same four questions:

| | What it covers |
|---|---|
| Connect | MCP over shared HTTP (`http://127.0.0.1:<port>/mcp/<token>`) or stdio (`seogo serve`) |
| Session start | how the room/session context (`seogo bundle`) reaches the model |
| Identity | which room/session is calling: `.seogo/client.toml` + room token file |
| Schedule | how the daily commit runs: built-in scheduler, OS scheduler, or the client's own automation |

These work without a feature of one client:

* context injection: `seogo bundle` (CLI, server first, files as fallback)
* identity: `.seogo/client.toml` (see [docs/clients/client-toml.md](../docs/clients/client-toml.md))
* scheduling: `[commit.schedule]` or the OS scheduler ([os-scheduler](os-scheduler/))
* notifications: `[hooks] on_commit` / `on_change` commands

`seogo setup --connect` uses the adapters that are part of the program: [`embedded.rs`](embedded.rs) lists them. Each has an
`adapter.toml` (the commands that list its targets and tools, where the instructions are) and the section for the
instructions, in each language with and without personas; `computers.<language>.md` has steps of the guide topic `other-pc`. When you change a section, raise `SECTION_VERSION` in
`src/connect.rs`. A workspace can't add or change an adapter.

Guides: [docs/clients](../docs/clients/README.md).
