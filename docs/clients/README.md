# Connecting clients

seogo serves any MCP client. Two ways to connect:

* **Shared HTTP** (recommended when several agents use one workspace): one
  `seogo serve --http` per workspace, every client uses
  `http://127.0.0.1:<port>/mcp/<token>` (`seogo token` prints it). One process,
  one cache, one write lock.
* **stdio**: the client starts `seogo --workspace <dir> serve` itself. Simple,
  but every client has its own process. While the shared HTTP server runs too, the
  stdio one hands its calls to it, so that one process writes
  ([server-outage.md](../server-outage.md#stdio-servers)).

Session context does not depend on MCP: `seogo bundle` prints the room or
session context (asking a running server first, reading files otherwise), so a
client hook or a plain instruction can inject it.

| Client | Guide | Connect | Session start | Identity |
|---|---|---|---|---|
| Orca | [orca.md](orca.md) | HTTP (`orca bot tools add`) | `seogo setup --connect` writes it into the instructions of the bot | room name + room token per chat |
| Claude Code | [claude-code.md](claude-code.md) | HTTP or stdio | `SessionStart` hook runs `seogo bundle` | `.seogo/client.toml` |
| Codex | [codex.md](codex.md) | stdio or HTTP | AGENTS.md line | `.seogo/client.toml` |
| Gemini CLI, Antigravity | [gemini.md](gemini.md) | HTTP (`httpUrl`) or stdio | GEMINI.md line | `.seogo/client.toml` |
| Cursor, VS Code | [cursor-vscode.md](cursor-vscode.md) | HTTP | rules file line | `.seogo/client.toml` |
| Claude Desktop | [claude-desktop.md](claude-desktop.md) | stdio | project instructions | `--workspace` |

Also: [client-toml.md](client-toml.md) (identity), [scheduling.md](scheduling.md)
(daily commit), templates in [adapters/](../../adapters/).
