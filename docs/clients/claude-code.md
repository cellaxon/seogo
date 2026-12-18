# Claude Code

## Connect (project scope, nothing in your user settings)

Shared HTTP server:

```sh
# `seogo token` prints this workspace's MCP URL; the token is the last part
export SEOGO_TOKEN="$(seogo --workspace /path/to/workspace token | sed 's#.*/mcp/##')"
claude mcp add --scope project --transport http seogo "http://127.0.0.1:47821/mcp/\${SEOGO_TOKEN}"
```

PowerShell:

```powershell
$env:SEOGO_TOKEN = (seogo --workspace <workspace folder> token) -replace '.*/mcp/', ''
claude mcp add --scope project --transport http seogo 'http://127.0.0.1:47821/mcp/${SEOGO_TOKEN}'
```

This writes `.mcp.json` like [adapters/claude-code/.mcp.json](../../adapters/claude-code/.mcp.json);
`${SEOGO_TOKEN}` is expanded from the environment, so the file can be
committed. stdio instead:

```sh
claude mcp add --scope project seogo -- seogo --workspace /path/to/workspace serve
```

## Session start

[adapters/claude-code/.claude/settings.json](../../adapters/claude-code/.claude/settings.json)
runs `seogo bundle` in a `SessionStart` hook; its output is added to the
session context. `seogo bundle` reads `.seogo/client.toml` for the workspace
and room, asks the running server, and falls back to reading the files.

## Identity and writes

Room and token come from `.seogo/client.toml`; add `--with-room-token` to the
hook command if the session should write (see [client-toml.md](client-toml.md)).

Checked locally with Claude Code 2.1 (`claude -p --mcp-config .mcp.json
--strict-mcp-config --settings .claude/settings.json`): the hook injected the
room bundle, and search, memory_add and memory_list worked over HTTP.
