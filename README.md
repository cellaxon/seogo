# seogo

**English** | [한국어](README.ko.md)

**seogo is a shared library for a team of AI agents: it keeps rules, personas, memory and research as plain files and serves them, so every session starts from the same context and leaves behind what it learned.**

> Status: pre-release (0.4 in development). Interfaces may still change.

Using Orca? Go to [Start in Orca](#start-in-orca).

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

The macOS files are built for every release but **not tested**: the tests run on Windows and
Linux only. If something fails on a Mac, please open an issue.

Release files carry GitHub build attestations: `gh attestation verify <file> --repo github.com/cellaxon/seogo`.
The installers check the binary against `SHA256SUMS`; to check the installer
itself first, download it and verify it before running it:

```sh
curl -fsSLO https://github.com/cellaxon/seogo/releases/latest/download/install.sh
gh attestation verify install.sh --repo github.com/cellaxon/seogo && sh install.sh
```

**2. Try the example team** (made-up people, two rooms, a few memories)

```sh
git clone --depth 1 https://github.com/cellaxon/seogo
cp -r seogo/examples/team my-team
cd my-team
seogo check                       # "ok": true, 11 nodes, no warnings
seogo search "event log"          # finds a memory of Ada
seogo bundle session 01           # all a session in room 01 needs: the room, its rules, who is in it
```

The last text is what an agent gets from one call of the `context_bundle` tool
(`name` = `session`, `id` = `01`). If `seogo check` reports an unknown setting, the
example is newer than your seogo: clone with `--branch v<your version>`.

**3. Serve** — in the workspace folder (`my-team`), pick one

* Shared HTTP server (one per workspace, many clients), in its own terminal; Ctrl+C stops it:

  ```sh
  seogo serve --http              # 127.0.0.1 only
  ```

  `seogo token` in another terminal prints its URL, `http://127.0.0.1:47891/mcp/<token>`
  (47891 is the port of the example; `seogo init` proposes 47821). `seogo service install`
  prints the command that starts the server at login.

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
claude mcp add --scope project --transport http seogo 'http://127.0.0.1:47891/mcp/${SEOGO_TOKEN}'
```

The guides and templates use port 47821; for this example, change it to 47891.
Then ask the agent to call `context_bundle` with name `session` and id `01`.

Any client can also get the session context without MCP: `seogo bundle` prints
it (from the running server, or straight from the files) — ideal for a
session-start hook. A project's room and workspace go in
[`.seogo/client.toml`](docs/clients/client-toml.md).

**5. Use your own folder** (`seogo init` asks a few questions and writes `seogo.toml`;
nothing is writable unless you say so)

```sh
cd my-notes
seogo init
seogo check                       # loads everything and runs the checks
```

From 0.4.0 `init` also writes `.seogo/setup.toml`, and `seogo setup --apply` then creates the tokens,
writes seogo's rules for agents into `AGENTS.md` and, on Windows, starts the server now and at every
login (elsewhere `seogo service install` prints the commands).

The config says which files are read. `init` writes one of three layouts: `notes` reads
`notes/**/*.md`, `personas` reads the folders `people/*` (with the first person of `init` also `rooms/` and `rules/`), `wiki` reads `wiki/**/*.md`. If your
files are elsewhere, change `pattern` (for a wiki, `pages`) in `seogo.toml`; `seogo check` warns
about every type for which it read nothing and says where it looked. A note's id is its file
name, so files with the same name in different folders (`docs/a/index.md`, `docs/b/index.md`)
become one node without a warning: when you widen `pattern`, change the `id` line of the same
source to `id = { from = "path" }`. With the first person, `init` also defines
the bundles for a room; without, it defines none: take the `[[bundles]]` of
[examples/team](examples/team/seogo.toml) as a start ([reference](docs/config.md#bundles)).

**6. Tell the agents** — add `[agents]` to `.seogo/setup.toml` (from 0.4.0 `seogo init`
writes it) and run `seogo setup --apply`: the workspace's `AGENTS.md` gets seogo's rules for every
agent (preparing a room, tools and write rights, approvals, server failures,
memory), and later versions update the sections nobody edited. `seogo doctor`
flags tool names that changed. See [docs/agents-md.md](docs/agents-md.md).

**7. Let an agent help** (from 0.4.0) — ask a connected agent to help you set the workspace up. The
`workspace_guide` tool (or `seogo guide`) tells it what is missing and how to add a person or a
room with you, one question at a time; it asks before it changes anything.

seogo loads a folder of Markdown, JSONL, TOML and YAML files into an in-memory graph and lets
agents fetch exactly the context they need in one call. The files stay the source of truth.

## Start in Orca

From nothing to a first answer by a person of your team, with seogo 0.3.1 and the made-up example team.
[Orca](https://github.com/stablyai/orca) runs the bots; seogo gives a bot its people and what they know.
For other clients, see [Quick start](#quick-start).

**1. Add a bot.** In Orca's sidebar, under **Bots**, select **+**, then **New bot**, and choose
to start with an empty bot. Name it `helper`, check the line that says where it runs, and select **Create**
([Orca's guide](https://github.com/stablyai/orca/blob/main/docs/site/content/docs/bots/index.mdx)).
You need not add the team's folder to Orca as a project: step 5 tells the bot where it is.

Run the `orca` commands below in a terminal inside Orca. In another terminal the command may be missing, and on
Linux it is called `orca-ide` there (`orca` can be the screen reader). `orca bot list` shows the name of the bot.

**2. Install seogo.** Windows (PowerShell):

```powershell
irm https://github.com/cellaxon/seogo/releases/latest/download/install.ps1 | iex
```

macOS / Linux:

```sh
curl -fsSL https://github.com/cellaxon/seogo/releases/latest/download/install.sh | sh
```

On macOS and Linux the installer may print a line that puts seogo on your `PATH`. Add that line to the settings file
of your shell (`~/.zshrc` for zsh, the default on macOS; `~/.profile` or `~/.bashrc` for bash). The macOS build is not tested.

Then open a new terminal, so that it finds the command. This must say 0.3.1 or newer:

```sh
seogo --version
```

**3. Get a team and start its server.** These lines work in PowerShell and in sh:

```sh
git clone --depth 1 --branch v0.3.1 https://github.com/cellaxon/seogo
cp -r seogo/examples/team my-team
cd my-team
seogo check
seogo serve --http
```

`seogo check` must say `"ok": true`. The last line is the server: leave this terminal open. In a second terminal, in `my-team`, `seogo status` says `"ok":true`. Later, `seogo service install` prints
the command that starts the server at every login.

**4. Give the bot the seogo tools.** In a terminal inside Orca, in `my-team`. The address holds a secret token; this
way you need not copy it. Windows (PowerShell):

```powershell
orca bot tools add (seogo token) --name seogo --bot helper
```

macOS / Linux:

```sh
orca bot tools add "$(seogo token)" --name seogo --bot helper
```

**5. Tell the bot to answer as your people.** Open `~/.orca/bots/helper/SOUL.md` in an editor and add this
below its first paragraph. Replace `<folder>` with the full path of `my-team`, with `/` also on Windows. Leave `<id>` as it is.

```markdown
## Before every answer (seogo)

I am not a general assistant here. I answer as one of the people in `<folder>`, always: also a greeting, a one-line question, or a report about work.

1. **Prepare first.** If this chat does not hold the text of the room yet, my first step is the seogo tool `context_bundle` with name `session` and id `Build`. In a chat titled like another room, the id is that title.
2. **Then speak.** The person my owner names answers, else the team lead. Every answer begins with that person's label from the text, like `**🦊 [Build/Lead] Ada Example**:`, in their voice and in my owner's language.
3. **If the tool is missing or fails,** I say so and run `seogo --workspace "<folder>" bundle session --room <id> --direct` instead, with the id from step 1.
4. **To change people or rooms,** I edit the files in that folder with my own file tools, like the ones that are there; a new room also needs its number in `seogo.toml`. I do not use the `node_` tools and never ask for a token. I show the change and wait for a yes. Then I call `workspace_check` until it finds no errors.
```

**6. Say hello** in the bot's **Home Chat**: "Hi! What should we work on first?" It worked when the answer
begins with the name label of a person:

> **🦊 [Build/Lead] Ada Example**: Hi! I don't have a task yet. What do you want built first?

| If not | Look at |
|---|---|
| The bot does not see the seogo tools | `orca bot tools --bot helper` must list `seogo` (it can print the token, so do not share its output). Then start a new chat: one that was open may not have them. |
| The bot says that seogo fails | `seogo status` in `my-team`. With `"running":false`, run `seogo serve --http` again. |
| An answer has no name label | Step 5: is the text in `SOUL.md`, and does the path in it exist? Then start a new chat. |

**7. Go on by asking.** The bot shows what it will change and waits for your yes:

- "Add Sora, a designer, to the Build team. She is warm and asks one thing at a time."
- "Make a Design room and move Sora there as its lead."

A chat titled `Design` then belongs to that room. More: [seogo with Orca](docs/clients/orca.md) (write rights, daily
commit), [all settings](docs/config.md), [your own folder](#quick-start) (step 5 of the quick start).

## What it does

- **Context bundles** — one tool call returns everything a session needs: the rules of a room,
  who its active members are, and the persona docs and recent memories of those who speak, read
  from the files as they are now. If files that must agree do not (a room's member table and the roster), the bundle is
  refused instead of served.
- **Multi-persona management** — personas with identity, voice, memory, groups, relations,
  resources and lifecycle states (active, dormant, left; who left can return); roster changes as an
  append-only event log; templates for new personas; batch lookups.
- **LLM wiki** — ingest raw sources, let the model write interlinked pages with `[[links]]`;
  the wiki tools keep an index and a log, and a lint lists broken links, orphans, stale pages,
  numbers without a source and claims that may contradict each other. Per-folder areas make a
  folder read-only or give it its own lint rules; page edits can check a content hash so a concurrent edit is never overwritten.
- **Memory store** — dated one-line facts owned by personas, which agents add with a tool call.
  `seogo memory review` lists what is new, expired or repeated; seogo never merges or rewrites
  entries by itself. Two interchangeable backends: Markdown (git-reviewable) or SQLite (FTS5), with
  lossless migration in both directions. A SQLite store travels through git too: `seogo commit`
  and `seogo sync` export it as entry files, and a clone rebuilds the database from them. The first commit
  puts every entry into git; ignore the export folder in `.gitignore` to keep memory out.
- **Search and relations** — full-text search, aliases, `node_related` traversal, structured filters.
- **Safe writes** — read-only by default; dry runs with diffs, allow-lists, atomic multi-file
  transactions, conflict detection, audit log, archive instead of delete.
- **Configuration, not code** — node types, folder layout, relations, checks, bundles and
  templates are defined in `seogo.toml`.
- **Local and private** — one shared server per workspace on `127.0.0.1` (Streamable HTTP) or
  stdio; the server makes no outbound connections. Commits are made only by `seogo commit` (by
  hand, from an OS scheduler, or from the opt-in built-in daily schedule) and by `seogo sync` (by
  hand), which also fetches, rebases and, only when confirmed, pushes (never tags); notification
  hooks are opt-in commands from a per-PC file outside the workspace, never from the repository.
- **Client-neutral** — the core knows no client; integrations are templates in `adapters/`.

## Commands

```
seogo [--workspace DIR] [--config FILE] <command>
  serve [--http|--stdio] [--port N] [--direct]   status   token [--room NAME]   check
  bundle [name] [target] [--room R] [--format markdown|json] [--direct] [--size]
  get <id>   search <text>   aliases
  import [--dry-run]   export --to <b:path>   migrate --from <b:path> --to <b:path> [--merge|--force] [--dry-run]
  memory add|list|search|review|upgrade   commit [--dry-run]   sync [--dry-run] [--push [--yes | --plan <code>]]
  setup [--apply [--yes | --plan <code>]] [--recheck]   doctor   mirror [--dry-run]   (--plan: from 0.4.0)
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
