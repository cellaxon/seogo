# Codex

**Only the connection is tested:** getting the texts of a room and searching memories over the shared HTTP server (2026-12-18, Codex 0.178,
with the code on the way to seogo 0.1.0). The rest of this page is not tested. See [what works where](README.md#what-works-where).

[adapters/codex/config.toml](../../adapters/codex/config.toml) shows both
forms for `[mcp_servers.seogo]`: stdio (`command`/`args`, no token) or the
shared server (`url`). Keep the URL with its token in your user config only.

Session start: add the line from [adapters/codex/AGENTS.md](../../adapters/codex/AGENTS.md)
to the project's `AGENTS.md`. Codex then runs `seogo bundle` (shell) or calls
the `context_bundle` tool once.

Identity: `.seogo/client.toml` in the project.

Non-interactive runs (`codex exec`) refuse MCP tool calls under the default
approval policy. Allow the seogo tools for the server, for example per run:

```sh
codex exec -c 'mcp_servers.seogo.url="http://127.0.0.1:47821/mcp/TOKEN"' \
           -c 'mcp_servers.seogo.default_tools_approval_mode="approve"' "..."
```
