# Gemini CLI and Antigravity

**Not tested:** this page and its sample settings were not tried with either tool. See [what works where](README.md#what-works-where).

Gemini CLI reads `mcpServers` from `.gemini/settings.json` (project) or the
user settings. Shared server with `httpUrl`
([adapters/gemini/settings.json](../../adapters/gemini/settings.json), `$SEOGO_TOKEN`
comes from the environment) or stdio
([settings.stdio.json](../../adapters/gemini/settings.stdio.json)).

Session start: add the line from [adapters/gemini/GEMINI.md](../../adapters/gemini/GEMINI.md)
to the project's `GEMINI.md`.

Antigravity uses the same `mcpServers` shape in its MCP settings; use the
stdio form if your version does not accept a URL. Check the field names in
your version's MCP settings screen.
