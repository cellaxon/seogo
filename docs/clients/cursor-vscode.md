# Cursor and VS Code

**Not tested:** this page and its sample settings were not tried with either tool. See [what works where](README.md#what-works-where).

Cursor: `.cursor/mcp.json` ([adapters/cursor/mcp.json](../../adapters/cursor/mcp.json)),
token from `${env:SEOGO_TOKEN}`.

VS Code (Copilot agent mode): `.vscode/mcp.json`
([adapters/vscode/mcp.json](../../adapters/vscode/mcp.json)); the token is asked
once and stored by VS Code (`${input:seogo-token}`).

Session start: add "call the seogo `context_bundle` tool once at the start" to the
project rules (`.cursor/rules`, `.github/copilot-instructions.md`).
