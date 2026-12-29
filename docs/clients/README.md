# Connecting clients

Built for Orca. It is designed to connect to other AI tools that support MCP, but that is not fully tested, and some features work only in Orca.

## What was tested

| Tool | How far |
|---|---|
| Orca | Used every day |
| Claude Code | Only automatic runs from the command line (`claude -p`), with Claude Code 2.1. 2026-12-18, with the code on the way to seogo 0.1.0: the session-start hook put in the texts of a room, and search, `memory_add` and `memory_list` worked over HTTP; the hook wasn't tested again with later versions. December 2026, with the code on the way to 0.4.0 and 0.5.0: answers from the personas of a folder, also from several at once, when it was also given the instructions that seogo writes for a bot in Orca. Typing in the terminal: not tested |
| Codex | Only the connection, to the shared HTTP server: getting the texts of a room and searching memories. 2026-12-18, Codex 0.178, with the code on the way to seogo 0.1.0 |
| Gemini CLI, Antigravity, Cursor, VS Code, Claude Desktop | Not tested. There are a guide and sample settings |

If you use one of them, an issue that says what worked and what did not helps.

## What works where

**Only in Orca**

| Feature | How |
|---|---|
| Connect a bot with one command | `seogo setup --apply --connect "orca=<bot>"` |
| Know the room by the title of the chat | [Connect](orca.md#connect) |
| Open the chat of a room | `seogo setup --apply --open-chat "<room>"`, or `--open-chats` for all |
| Tell the open chats that a name changed | `seogo setup --apply --tell-chats <number>` |
| The personas in the right sidebar | `seogo setup --apply --panel "<name>"`: Orca 1.4.246 or later, tried on Windows only. [More](orca.md#the-people-beside-the-chats) |
| Help with a picture for the bot | `seogo panel bot-picture`: tried on Windows only. [More](orca.md#connect) |
| Daily commit with a summary in the chat | `seogo setup --apply --nightly commit`, or `push` |
| What somebody should look at, once a week | `seogo setup --apply --weekly on` |

**More to do by hand with another tool**

| What | How |
|---|---|
| Connection | Put the server into the settings of the tool: the guides below |
| Room | [`.seogo/client.toml`](client-toml.md), or a line in the tool's instructions |
| Token of a room, for writing | `room_token_file` and `seogo bundle --with-room-token` ([client-toml.md](client-toml.md)). Not tested |
| Daily commit | Set up the [built-in schedule or the scheduler of the system](scheduling.md) yourself |

**Part of the server and the folder, so the same with every tool:** personas, rooms, rules, memories and the wiki; search; undo; choosing who
speaks; the questions of the first setup; keeping pictures; changing a name; checks; updates. That is how seogo is built; with other tools
only what the first table names was tested.

## Two ways to connect

* **Shared HTTP** (recommended when several agents use one workspace): one
  `seogo serve --http` per workspace, and its clients use
  `http://127.0.0.1:<port>/mcp/<token>` (`seogo token` prints it). One process,
  one cache, one write lock.
* **stdio**: the client starts `seogo --workspace <dir> serve` itself. Simple,
  but every client has its own process. While the shared HTTP server runs too, the
  stdio one hands its calls to it, so that one process writes
  ([server-outage.md](../server-outage.md#stdio-servers)).

Session context doesn't depend on MCP: `seogo bundle` prints the room or
session context (asking a running server first, reading files otherwise), so a
client hook or a plain instruction can inject it.

## Guides

| Client | Guide | Connect | Session start | Identity |
|---|---|---|---|---|
| Orca | [orca.md](orca.md) | HTTP (`orca bot tools add`) | `seogo setup --connect` writes it into the instructions of the bot | room name + room token per chat |
| Claude Code (tested in part) | [claude-code.md](claude-code.md) | HTTP or stdio | `SessionStart` hook runs `seogo bundle`; two more [for long conversations](claude-code.md#long-conversations) | `.seogo/client.toml` |
| Codex (connection tested) | [codex.md](codex.md) | stdio or HTTP | AGENTS.md line | `.seogo/client.toml` |
| Gemini CLI, Antigravity (not tested) | [gemini.md](gemini.md) | HTTP (`httpUrl`) or stdio | GEMINI.md line | `.seogo/client.toml` |
| Cursor, VS Code (not tested) | [cursor-vscode.md](cursor-vscode.md) | HTTP | rules file line | `.seogo/client.toml` |
| Claude Desktop (not tested) | [claude-desktop.md](claude-desktop.md) | stdio | project instructions | `--workspace` |

Also: [client-toml.md](client-toml.md) (identity), [scheduling.md](scheduling.md)
(daily commit), templates in [adapters/](../../adapters/).
