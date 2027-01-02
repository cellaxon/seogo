# seogo

**English** | [한국어](README.ko.md)

**Ask one question. Hear several points of view.**

seogo is a place to hear from several AI personas (MCP server). Each has a role, a voice and a memory of its own. Call several by name ("Sora, Ben, Seorangi, what do you think of the new sign-up screen?") or ask everyone ("What does everyone think?"). Rules, memories and research are kept as plain files, so what was decided still holds in a new conversation.

Built for Orca. It is designed to connect to other AI tools that support MCP, but that is not fully tested, and some features work only in Orca. Orca is not a CELLAXON product.

> Status: Preview (0.x). Interfaces may still change.

Start with [Start in Orca](#start-in-orca). For another tool, first see [what works where](#orca-and-other-tools), then [Quick start](#quick-start).

## Start in Orca

From nothing to a first conversation, in four steps, mostly by chat. They need seogo 0.6.1 or newer.
[Orca](https://github.com/stablyai/orca) runs the bots; seogo gives a bot its personas, their rooms and what they know.
For other tools, first see [Orca and other tools](#orca-and-other-tools), then [Quick start](#quick-start), both below.

**1. Make a bot.** In Orca's sidebar, under **Bots**, select **+**, then **New bot** → **Start from scratch**. Name it `helper`.
In the box *Who it is and what it does*, write one sentence, like "Helps me with my projects." Check that it runs on this
computer, and select **Create** ([Orca's guide](https://github.com/stablyai/orca/blob/main/docs/site/content/docs/bots/index.mdx)).

**2. Ask the bot to set seogo up.** Send it this:

```text
Install https://github.com/cellaxon/seogo on this computer, then make a my-team folder in my home folder and connect it to you. Read "Start in Orca" in README.md first. Ask me here, one at a time, what I need to decide. Before you do anything to the computer, show me in plain words what you will do and wait for my answer.
```

Answer what it asks. It says what it will do before it changes the computer, and waits for your yes. It installs seogo, makes the
folder with its first personas, Seorangi, a librarian cat who looks after it, Bori, a dog who tries
things first, and Dduktak, a beaver who measures before building, and connects itself: it gets the seogo tools and a marked section
in its instructions. The seogo server starts, now and at every login. If the bot can't do it, use [the terminal](#the-same-in-a-terminal).

**3. Say hello in a new chat.** The chat you are in doesn't have the new tools. Orca has no button for a new chat: press **＋** in the row of tabs and
choose **Claude Code** under the name of the bot ("helper · Side chats"). Write "Hi". You'll know it worked if the answer begins with a name label:

> **🐱 [Librarian] Seorangi**: Hi. I'm Seorangi, the librarian cat of this room. We could set this place up together. Mind if I ask a few things?

Say yes. At most seven questions follow, one at a time: what this place is for, what world its personas live in, who you
are, who else is there, what should stay on this computer. You can skip any of them, or say "you decide". You see a summary first, and nothing is written before your yes.

**4. Turn on the panel with your personas.** Only you can do this. In the left sidebar select **Plugins** → **Installed** → the name you chose for the panel →
**Review** → **Enable plugin**. Your personas then appear in the right sidebar, and a click calls one of them. An Orca older than 1.4.246 has no panels; everything else works without it.

**Go on by asking.** The bot shows what it will change and waits for your yes:

- "Add Sora, a designer. She is warm and asks one thing at a time."
- "Make a Design room and let Sora lead it."

### For the bot that sets this up

You are the bot that was sent the sentence of step 2. Talk in the user's language. Before each of the numbered parts say in plain words what it does, and wait for a yes.
Never use `--yes`, and never print a token.

1. **Install.** If `seogo --version` answers with 0.6.1 or newer, skip this. Over an older one the installer first shows a plan and says how to go on. Windows (PowerShell): `irm https://github.com/cellaxon/seogo/releases/latest/download/install.ps1 | iex`.
   macOS and Linux: `curl -fsSL https://github.com/cellaxon/seogo/releases/latest/download/install.sh | sh`. Your shell may not know the new `PATH` yet: then call
   `& "$env:LOCALAPPDATA\Programs\seogo\bin\seogo.exe"` (PowerShell), `"$LOCALAPPDATA/Programs/seogo/bin/seogo.exe"` (Git Bash) or `~/.local/bin/seogo` (macOS, Linux) in the place of `seogo`.
2. **Make the folder.** `seogo init "$HOME/my-team" --preset personas --lang en --access full` (`--lang ko` for Korean). First say what `--access full` means: the agents
   connected to this folder may add and change its files. If they should not, use `--access read-only`; then nobody can be added in the chat. With these options it asks nothing
   when it has no terminal and takes the usual answers; if your shell has a terminal, give it an empty input (`</dev/null`, in PowerShell `$null | seogo init ...`).
   When the folder has a `seogo.toml` already, leave this part out.
3. **Show what the connection does.** Ask for a name for the panel with the personas (at most 24 characters, for example "Members"; `none`: no panel). Then in the new folder:
   `seogo setup --connect "orca=helper" --lang en --panel "Members"`, with your own name, as `orca bot list` shows it, in place of `helper`. This changes nothing. Tell the user in plain words
   every action marked `would` (when it answers in words: what stands under "What seogo will do on this computer"): the server that starts now and at login, your tools, the section in your instructions, the panel.
4. **Do it after a yes.** Run the command that `next` in that answer names, `seogo setup --apply ... --plan <code>`. It does exactly what was shown. When it says that the plan is another
   one now, show the new one and ask again. `seogo status` says when the server answers.
5. **Hand over.** Tell the user the steps 3 and 4 that are theirs, further above: the new chat with **＋**, "Hi", and how to turn the panel on. You cannot do these two, and this chat does not see the new tools.
   Orca need not be restarted: the section in your instructions has the full path of `seogo` for a shell that does not find it.

### The same in a terminal

Instead of step 2, open a terminal inside Orca and stay in it. Windows (PowerShell):

```powershell
irm https://github.com/cellaxon/seogo/releases/latest/download/install.ps1 | iex
```

macOS / Linux (it may print two lines for your `PATH`: paste both; the macOS build isn't tested):

```sh
curl -fsSL https://github.com/cellaxon/seogo/releases/latest/download/install.sh | sh
```

Then:

```sh
seogo init my-team
```

Enter takes the proposed answer. After the folder it asks which bot should answer from it (type the number of `helper`), in which language its
instructions should be, whether it should do something every day, and which name the panel gets. It shows everything it is going to do on this computer;
type `y` to go on. Then go on with step 3.

When it says that systemd doesn't answer, open a second terminal in `my-team`, run `seogo serve --http` and leave it open.
Then run `seogo setup --apply` in `my-team` once more: the bot gets the tools only from a running server.

A colleague who clones the folder runs the same command on it, `seogo init <folder>`. It then asks only about their computer.

### When something is wrong

| If something is wrong | Look at |
|---|---|
| The terminal doesn't find `seogo` | Close Orca, start it again and open a new terminal: a program that was running may not know the new `PATH`. A connected bot has the full path in its instructions and needs no restart. |
| `init` stopped halfway | Run `seogo init my-team` again: it picks up where it left off. |
| It didn't ask for a bot | `orca bot list` in the same terminal must show `helper` (on Linux outside of Orca the command is `orca-ide`). Then run `seogo setup --apply --connect "orca=helper"` in `my-team`. |
| The bot doesn't see the seogo tools | Open a new chat with **＋**. If that doesn't help, `orca bot tools --bot helper` must list `seogo` (it can print a secret token, so don't share its output). |
| The bot says that seogo fails | `seogo status` in `my-team`. With `"starting":true`, wait; else `seogo doctor` says why it didn't start. |
| An answer has no name label | `seogo doctor` in `my-team` says whether the section is in the bot's instructions. Then open a new chat. |
| The panel isn't under **Installed** | `seogo setup --apply --panel "Members"` in `my-team` makes it. |

**A chat for another room.** The Home Chat belongs to the first room. For the `Design` room, open a new chat with **＋** and rename its tab
to exactly the name of the room, `Design`. If the bot still answers as in the first room, let seogo open the chat instead:
`seogo setup --apply --open-chat "Design"`. When you ask the bot for a new room, it can open the chat, too. On a new computer
`seogo setup --apply --open-chats` opens one for every room that has none, after asking you to confirm; in each the bot answers once.

More: [seogo with Orca](docs/clients/orca.md) (daily commit, disconnecting, by hand), [all settings](docs/config.md).

## Orca and other tools

seogo is used in Orca every day. Of the other tools, only two were tried, and only in part: Claude Code with automatic
runs from the command line (`claude -p`), and Codex for the connection only. For Gemini CLI, Antigravity, Cursor, VS Code and Claude Desktop there are
guides and sample settings, but they aren't tested.

| | What |
|---|---|
| Only in Orca | Connecting with one command, knowing the room by the title of the chat, opening the chats of rooms, the panel of personas, the daily commit with one option |
| More to do by hand elsewhere | The connection, the room, the token of a room, the daily commit |
| Part of the server and the folder, so the same | Personas, rooms, rules, memories, the wiki, search, undo, pictures, changing a name, checks, updates |

The whole list, and what was tested when: [docs/clients](docs/clients/README.md).

## Quick start

For other tools, for upgrading, or to try the example team first. To begin in Orca, [Start in Orca](#start-in-orca) is all you need.

**1. Install** (no admin rights; checksums are verified)

```sh
# macOS / Linux
curl -fsSL https://github.com/cellaxon/seogo/releases/latest/download/install.sh | sh
```

```powershell
# Windows
irm https://github.com/cellaxon/seogo/releases/latest/download/install.ps1 | iex
```

Or build from source, inside a clone of this repository: `cargo install --locked --path .`

The macOS files are built for every release but **not tested**: the tests run on Windows and
Linux only. If something fails on a Mac, open an issue.

Release files carry GitHub build attestations: `gh attestation verify <file> --repo cellaxon/seogo`.
The installers check the binary against `SHA256SUMS`, and against its attestation when `gh` is
installed and logged in; to check the installer itself first, download it and verify it before running it:

```sh
curl -fsSLO https://github.com/cellaxon/seogo/releases/latest/download/install.sh
gh attestation verify install.sh --repo cellaxon/seogo && sh install.sh
```

**Upgrading an existing install:** run `seogo update`. It downloads the new version, checks the workspace of every running server with it, shows
what it will do and asks. It then replaces the program and restarts the servers one at a time; if one doesn't start, all go back
to the previous version. `seogo update --back` goes back later, and an interrupted run resumes when you run `seogo update` again. Then open a new chat in
your agent program. On macOS it replaces the program and says how to restart the servers. 0.3.x and 0.4.0 don't have the command: run the
installer above once more; it does the same. For an older version, follow
[Replace the version on a computer](docs/release-checklist.md#2-replace-the-version-on-a-pc) by hand; it also has the details.

**2. Try the example team** (made-up personas, two rooms, a few memories)

```sh
git clone --depth 1 https://github.com/cellaxon/seogo
cp -r seogo/examples/team my-team
cd my-team
seogo check                       # "ok": true, 15 nodes, no warnings
seogo search "event log"          # finds a memory of Ada
seogo bundle session 01           # all a session in room 01 needs: the room, its rules, who is in it
```

The output of that last command is what an agent gets from one call of the `context_bundle` tool
(`name` = `session`, `id` = `01`). If `seogo check` reports an unknown setting, the
example is newer than your seogo: clone with `--branch v<your version>`.

**3. Serve**: in the workspace folder (`my-team`), pick one

* Shared HTTP server (one per workspace, for all its clients), in its own terminal; Ctrl+C stops it:

  ```sh
  seogo serve --http              # 127.0.0.1 only
  ```

  In another terminal, inside `my-team`, `seogo token` prints its URL, `http://127.0.0.1:47891/mcp/<token>`
  (47891 is the port of the example; `seogo init` proposes 47821, or the next free one).
  In a folder made by `seogo init`, `seogo setup --apply` starts the server, now and at every login.

* stdio (the client starts seogo itself): `seogo --workspace <folder> serve`

The client example below reads the token from `SEOGO_TOKEN`. Set it in the
shell that starts the client (only the part after `/mcp/`; it is a secret, so
keep it out of files you commit and out of shared shell history):

```sh
export SEOGO_TOKEN="$(seogo token | sed 's#.*/mcp/##')"           # macOS / Linux
```

```powershell
$env:SEOGO_TOKEN = (seogo token) -replace '.*/mcp/', ''          # Windows (this session)
```

**4. Connect a client**: each tool has a guide in [docs/clients](docs/clients/README.md), which also says how far it was
tested, and a template in [adapters/](adapters/). For example, Claude Code over HTTP:

```sh
claude mcp add --scope project --transport http seogo 'http://127.0.0.1:47891/mcp/${SEOGO_TOKEN}'
```

The guides and templates use port 47821; for this example, change it to 47891.
Then ask the agent to call `context_bundle` with name `session` and id `01`.

The session context is also there without MCP: `seogo bundle` prints
it (from the running server, or straight from the files), for a tool that can run
a command, for example in a session-start hook. A project's room and workspace go in
[`.seogo/client.toml`](docs/clients/client-toml.md).

**5. Use your own folder**: `seogo init` asks a few questions and writes `seogo.toml`. One of them is
who may write: with a first persona it proposes that every room may, without one that nobody may.

```sh
seogo init my-notes               # a new folder, or one that is there: also a clone from a colleague
cd my-notes
```

In a terminal it then sets up this computer: it shows what it is going to do and asks. After a yes it creates the
tokens, writes seogo's rules for agents into `AGENTS.md` and starts the server, now and at every login (Windows and
Linux; macOS too, but that isn't tested). `seogo setup` shows the same again later, and `--apply` does it.
`seogo check` loads everything and runs the checks.

The config says which files are read. `init` writes one of three layouts: `notes` reads
`notes/**/*.md`, `wiki` reads `wiki/**/*.md`, and `personas` with the first persona of `init` reads the
lists `people.jsonl` and `rooms.jsonl` and the folders `people/`, `rooms/`, `rules/` and `memories/`
(without that persona only `people/*`). If your files are elsewhere, change `pattern` (for a wiki, `pages`) in `seogo.toml`; `seogo check` warns
about every type for which it read nothing and says where it looked. A note's id is its file
name, so files with the same name in different folders (`docs/a/index.md`, `docs/b/index.md`)
become one node, and `seogo check` warns about it: when you widen `pattern`, change the `id` line of the same
source to `id = { from = "path" }`. With the first persona, `init` also defines
the bundles for a room; without, it defines none: take the `[[bundles]]` of
[examples/team](examples/team/seogo.toml) as a start ([reference](docs/config.md#bundles)).

**6. Tell the agents**: `seogo init` has set this up already. In a workspace that has no `[agents]` in
`.seogo/setup.toml`, add it and run `seogo setup --apply`. The workspace's `AGENTS.md` gets seogo's rules for every
agent (preparing a room, tools and write rights, approvals, server failures,
memory), and later versions update the sections nobody edited. `seogo doctor`
flags tool names that changed. See [docs/agents-md.md](docs/agents-md.md).

**7. Let an agent help**: ask a connected agent to help you set the workspace up. The
`workspace_guide` tool (or `seogo guide`) tells it what is missing and how to add a persona or a
room with you, one question at a time; it asks before it changes anything.

**Is all well?** `seogo doctor --format text` says it in plain words, and `seogo doctor --fix`
shows what seogo can put right, asks, and does it ([more](docs/config.md#seogo-doctor-in-plain-words-and-what-it-can-fix)).

seogo loads a folder of Markdown, JSONL, TOML and YAML files into an in-memory graph and lets
agents fetch exactly the context they need in one call. The files stay the source of truth.

## What it does

- **Context bundles**: one tool call returns everything a session needs: the rules of a room,
  who its active members are, and the persona docs and recent memories of those who speak, read
  from the files as they are now. If files that must agree don't (a room's member table and the roster), the bundle is
  refused instead of served.
- **Multi-persona management**: personas with identity, voice, memory, groups, relations,
  resources and lifecycle states (active, dormant, left; those who left can return); roster changes as an
  append-only event log; templates for new personas; batch lookups.
- **LLM wiki**: ingest raw sources, let the model write interlinked pages with `[[links]]`;
  the wiki tools keep an index and a log, and linting lists broken links, orphans, stale pages,
  numbers without a source and claims that may contradict each other. Per-folder areas make a
  folder read-only or give it its own lint rules; page edits can check a content hash so a concurrent edit is never overwritten.
- **Memory store**: dated one-line facts owned by personas, which agents add with a tool call.
  `seogo memory review` lists what is new, expired or repeated; seogo never merges or rewrites
  entries by itself. Two interchangeable backends: Markdown (git-reviewable) or SQLite (FTS5), with
  lossless migration in both directions. A SQLite store travels through git too: `seogo commit`
  and `seogo sync` export it as entry files, and a clone rebuilds the database from them. The first commit
  puts every entry into git; ignore the export folder in `.gitignore` to keep memory out.
- **Private memory**: what you say about health, money or family can stay on this computer: never in a commit, a push, a search or
  an export, and deleted for good when you ask. It isn't encrypted. [How](docs/config.md#private-memory).
- **Pictures of your personas**: one portrait each, [expressions](docs/config.md#expressions) such as a smile for their answers, references for new pictures, and all other photos with a
  scene and a description. Ask your agent to sort the pictures; it asks one question at a time and picks up where you
  left off. seogo keeps the list, finds photos by persona or scene, and picks one at random. Your files aren't moved or deleted.
- **Somebody new, with pictures**: say "make me somebody new". Your agent draws three candidates, you choose one and find a name together, and it adds the whole body, a few expressions and a scene, or takes pictures of your own. About five questions; stop and go on
  whenever you like. "Make pictures for Ben" does the same for a persona you have: what is missing, or a whole new set. Needs an agent that can run commands. [How](docs/config.md#somebody-new).
- **Keep a photo or a video**: say "keep this photo" in a chat. seogo stores a smaller copy without the place it was taken,
  or a video as it is, with your description. The original stays where it is. Needs a place for new files in `seogo.toml`. [How](docs/config.md#keeping-a-photo).
- **A new name, everywhere**: give a persona or a room another name, and it changes in the texts, folders, photos and memories
  at once. You see every place first, and it can be undone. [How](docs/config.md#changing-a-name).
- **Packs and backups**: give personas and their world to somebody else as one file, without your memories, or take in the pack of somebody else. And keep a backup of the whole folder, memories too, for
  yourself. [Packs](docs/config.md#a-pack-of-somebody-else), [backups](docs/config.md#backups).
- **Call by face**: in Orca, the personas of your folder can be in the right sidebar. A click on a face calls that persona in the
  chat of the room you chose. [How](docs/clients/orca.md#the-people-beside-the-chats).
- **Several computers**: your bot stays on one computer, with its folder and seogo, and can start work on the others through Orca's remote connection.
  Its chats can be continued there, too, and there is nothing to merge. Say "I want to use my other computer, too", or [read how](docs/clients/orca.md#several-computers). When no computer can stay on,
  or you must work offline, each can have a copy of the repository: `seogo sync` brings them together, or the server fetches what the others pushed [once you turn that on](docs/config.md#receiving-from-other-pcs).
- **Search and relations**: full-text search, aliases, `node_related` traversal, structured filters.
- **Safe writes**: read-only unless the configuration allows more; dry runs with diffs, allow-lists, atomic multi-file
  transactions, conflict detection, audit log, archive instead of delete.
- **Configuration, not code**: node types, folder layout, relations, checks, bundles and
  templates are defined in `seogo.toml`.
- **Local and private**: one shared server per workspace on `127.0.0.1` (Streamable HTTP) or
  stdio; the server makes no outbound connections, unless you let it fetch what your other computers pushed (`seogo setup --apply --receive 30`). Commits are made only by `seogo commit` (by
  hand, from an OS scheduler, or from the opt-in built-in daily schedule), by `seogo sync` (by hand, or from an opt-in nightly job) and by
  `seogo doctor --fix` (after you confirm). `seogo sync` also fetches, puts this computer's commits on top of those of your other computers and
  pushes only when confirmed; the nightly job does so only when you set it up with `--nightly push`. Tags are never pushed. Notification
  hooks are opt-in commands from a file on each computer, outside the workspace, never from the repository.
- **Built for Orca**: some features work [only there](#orca-and-other-tools). What belongs to one tool is kept apart from the core, in `adapters/`.

## Commands

```
seogo [--workspace DIR] [--config FILE] <command>
  serve [--http|--stdio] [--port N] [--direct]   status   token [--room NAME]   check
  bundle [name] [target] [--room R] [--format markdown|json] [--direct] [--size]
  get <id>   search <text>   aliases
  import [--dry-run]   export --to <b:path> [--private-only]   migrate --from <b:path> --to <b:path> [--merge|--force] [--dry-run]
  memory add|list|search|review|upgrade|pending   commit [--dry-run]   sync [--dry-run] [--push [--yes | --plan <code>]] [--receive]
  setup [--apply [--yes | --plan <code>]] [--recheck] [--receive <minutes>|off]   doctor [--format text] [--fix]   mirror [--dry-run] [--private yes|no]
  update [--to VERSION | --from DIR | --back] [--plan <code>]   rename <id>   summary   guide [topic]   flush
  pack check|import|export   backup [--people WHO] [--private]   restore <backup> --into DIR | --people WHO
  approve [<code>]   call <tool> --json ARGS [--direct]   init [DIR]   service install|uninstall
```

Design: [docs/DESIGN.md](docs/DESIGN.md). Configuration reference: [docs/config.md](docs/config.md).
Examples: [examples/](examples/). Compatibility (0.x) and MSRV: [docs/compatibility.md](docs/compatibility.md). Upgrading from 0.1: [docs/upgrade-0.2.md](docs/upgrade-0.2.md). Replacing a running server and going back: [docs/release-checklist.md](docs/release-checklist.md). Planned work: [docs/ROADMAP.md](docs/ROADMAP.md).
Changes: [CHANGELOG.md](CHANGELOG.md).

## License

Copyright (c) 2026 CELLAXON Inc. and seogo contributors.

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option. The libraries in the programs have their own licenses: [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt), which is in every download too.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion
in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above,
without any additional terms or conditions.
