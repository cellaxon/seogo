# seogo

**English** | [한국어](README.ko.md)

**seogo is a shared library for a team of AI agents: it keeps rules, personas, memory and research as plain files and serves them, so every session starts from the same context and leaves behind what it learned.**

> Status: pre-release (0.x). Interfaces may still change.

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

**5. Use your own folder** (`seogo init` asks a few questions and writes `seogo.toml`. One of them is
who may write: with a first person it proposes that every room may, without one that nobody may)

```sh
cd my-notes
seogo init
seogo check                       # loads everything and runs the checks
```

`init` also writes `.seogo/setup.toml`, and `seogo setup --apply` then creates the tokens,
writes seogo's rules for agents into `AGENTS.md` and, on Windows, starts the server now and at every
login (elsewhere `seogo service install` prints the commands).

The config says which files are read. `init` writes one of three layouts: `notes` reads
`notes/**/*.md`, `wiki` reads `wiki/**/*.md`, and `personas` with the first person of `init` reads the
lists `people.jsonl` and `rooms.jsonl` and the folders `people/`, `rooms/`, `rules/` and `memories/`
(without that person only `people/*`). If your files are elsewhere, change `pattern` (for a wiki, `pages`) in `seogo.toml`; `seogo check` warns
about every type for which it read nothing and says where it looked. A note's id is its file
name, so files with the same name in different folders (`docs/a/index.md`, `docs/b/index.md`)
become one node without a warning: when you widen `pattern`, change the `id` line of the same
source to `id = { from = "path" }`. With the first person, `init` also defines
the bundles for a room; without, it defines none: take the `[[bundles]]` of
[examples/team](examples/team/seogo.toml) as a start ([reference](docs/config.md#bundles)).

**6. Tell the agents** — add `[agents]` to `.seogo/setup.toml` (`seogo init`
writes it) and run `seogo setup --apply`: the workspace's `AGENTS.md` gets seogo's rules for every
agent (preparing a room, tools and write rights, approvals, server failures,
memory), and later versions update the sections nobody edited. `seogo doctor`
flags tool names that changed. See [docs/agents-md.md](docs/agents-md.md).

**7. Let an agent help** — ask a connected agent to help you set the workspace up. The
`workspace_guide` tool (or `seogo guide`) tells it what is missing and how to add a person or a
room with you, one question at a time; it asks before it changes anything.

seogo loads a folder of Markdown, JSONL, TOML and YAML files into an in-memory graph and lets
agents fetch exactly the context they need in one call. The files stay the source of truth.

## Start in Orca

From nothing to a first conversation: follow the steps from top to bottom. They need seogo 0.4.0 or newer.
[Orca](https://github.com/stablyai/orca) runs the bots; seogo gives a bot its people, their rooms and what they know.
For other clients, see [Quick start](#quick-start).

**1. Add a bot.** In Orca's sidebar, under **Bots**, select **+**, then **New bot** → **Start from scratch**. Name it `helper`.
In the box *Who it is and what it does*, write one sentence, like "Helps me with my projects." Check that it runs on this
computer, and select **Create** ([Orca's guide](https://github.com/stablyai/orca/blob/main/docs/site/content/docs/bots/index.mdx)).
You need not talk to it yet.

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

Now open a new terminal **inside Orca** and use it for the next steps. This must say 0.4.0 or newer:

```sh
seogo --version
```

If the terminal does not find `seogo`, close Orca, start it again and open a new terminal: a program that was running
may not know the new `PATH`.

**3. Make a folder for your team.**

```sh
mkdir my-team
cd my-team
seogo init
```

`init` asks a few questions. Press Enter at each one to take the proposed answer. That puts in a first person, Seorangi, a
librarian cat who looks after the folder and helps you add people and rooms, and lets connected agents write to it.

**4. Connect the bot.** In the same folder:

```sh
seogo setup --apply
```

It asks which bot should answer from this folder (type the number of `helper`), in which language its instructions should
be, and whether it should do something every day (Enter: nothing). Then it shows everything it is going to do; type `y` to go on. The bot
gets the seogo tools and a marked section in its instructions.

On Windows this also starts the seogo server, now and at every login. On macOS and Linux start it yourself in a second
terminal, in `my-team`, and leave that open (`seogo service install` prints the commands that start it at every login):

```sh
seogo serve --http
```

`seogo status` in `my-team` must now say `"ok":true`.

**5. Say hello.** Select the bot in the sidebar, open a **New Chat** and write "Hi!". (The chat that was open before step 4
may not have the tools.) It worked when the answer begins with a name label:

> **🐱 [Librarian] Seorangi**: Hi. I'm Seorangi, the librarian cat of this room. It's pretty empty in here. Mind if I ask a few things?

Say yes. At most six questions follow, one at a time: what this place is for, what world its people live in, who you
are, who else is there. You can skip any of them, or say "you decide". You see a summary first, and nothing is written before your yes.

| If something is wrong | Look at |
|---|---|
| `seogo setup` did not ask for a bot | `orca bot list` in the same terminal must show `helper` (on Linux outside of Orca the command is `orca-ide`). Then run `seogo setup --apply --connect "orca=helper"`. |
| The bot does not see the seogo tools | Open a new chat. If that does not help, `orca bot tools --bot helper` must list `seogo` (it can print a secret token, so do not share its output). |
| The bot says that seogo fails | `seogo status` in `my-team`. With `"running":false`, run `seogo serve --http`. |
| An answer has no name label | `seogo doctor` in `my-team` says whether the section is in the bot's instructions. Then open a new chat. |

**6. Go on by asking.** The bot shows what it will change and waits for your yes:

- "Add Sora, a designer. She is warm and asks one thing at a time."
- "Make a Design room and let Sora lead it."

**A chat for another room.** The Home Chat belongs to the first room. For the `Design` room, open a **New Chat** and rename its tab
to exactly the name of the room, `Design`. If the bot still answers as in the first room, let seogo open the chat instead:
`seogo setup --apply --open-chat "Design"`.

More: [seogo with Orca](docs/clients/orca.md) (daily commit, disconnecting, by hand), [all settings](docs/config.md).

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
- **Pictures of your people** — one portrait each, references for new pictures, and all other photos with a
  scene and a description. Ask your agent to sort the pictures; it goes one question at a time and goes on where you
  stopped. seogo keeps the list, finds photos by person or scene, and picks one at random. Your files are not moved or deleted.
- **Search and relations** — full-text search, aliases, `node_related` traversal, structured filters.
- **Safe writes** — read-only unless the configuration allows more; dry runs with diffs, allow-lists, atomic multi-file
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
  setup [--apply [--yes | --plan <code>]] [--recheck]   doctor   mirror [--dry-run]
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
