# Client adapters

The seogo core (crate, MCP server, CLI) knows nothing about any client. Each
folder here shows how one client connects, as templates you copy into a
project. Every adapter answers the same four questions:

| | What it covers |
|---|---|
| Connect | MCP over shared HTTP (`http://127.0.0.1:<port>/mcp/<token>`) or stdio (`seogo serve`) |
| Session start | how the room/session context (`seogo bundle`) reaches the model |
| Identity | which room/session is calling: `.seogo/client.toml` + room token file |
| Schedule | how the daily commit runs: built-in scheduler, OS scheduler, or the client's own automation |

Generic mechanisms come first; client features are optional layers on top:

* context injection: `seogo bundle` (CLI, server first, files as fallback)
* identity: `.seogo/client.toml` (see [docs/clients/client-toml.md](../docs/clients/client-toml.md))
* scheduling: `[commit.schedule]` or the OS scheduler ([os-scheduler](os-scheduler/))
* notifications: `[hooks] on_commit` / `on_change` commands

Guides: [docs/clients](../docs/clients/README.md).
