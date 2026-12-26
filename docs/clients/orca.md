# Orca

Orca is the first adapter. Orca bots call MCP tools; chats (rooms) keep their
own history, and Orca automations run commands on a schedule.

For the first time, from a new bot to its first answer, follow
[Start in Orca](../../README.md#start-in-orca). This page has the rest.

## Connect

One command does it, with the server running:

```sh
seogo setup --connect "orca=<bot>"              # shows the plan and a code
seogo setup --apply --connect "orca=<bot>"      # asks, then registers the tools and adds the section
```

The bot gets the tools of the workspace and a section in `~/.orca/bots/<bot>/SOUL.md` that says which room a chat belongs to, to prepare
the room before an answer, and what to do when a tool fails. Open a new chat after that: an open one may not see the tools. See
[connections](../config.md#connections) for the options and what is never written.

A chat for another room: open a **New Chat** and rename its tab to exactly the name of the room. The bot finds the room by the title that
`orca bot chats --bot <bot>` shows. Or let seogo open it: `seogo setup --open-chat "<room>"` shows the plan, with `--apply` it opens a chat with that name.
On a new PC `seogo setup --open-chats` does this for every room without a chat; in each the bot answers once.
After a [changed name](../config.md#changing-a-name) `seogo setup --tell-chats <number>` tells the open chats of its rooms; in each the bot prepares the room again and answers once.
`seogo doctor` names chats whose title is nearly the name of a room.

By hand:

```sh
seogo --workspace <workspace> serve --http      # or: seogo service install (prints the login-start command)
seogo --workspace <workspace> token             # prints http://127.0.0.1:<port>/mcp/<token>
orca bot tools add http://127.0.0.1:<port>/mcp/<token> --name seogo --bot <bot>
```

`orca bot tools add` takes a URL only (no headers), which is why the token is
part of the path. The server listens on 127.0.0.1 only.

## Session start

Orca has no session-start hook for chats. `seogo setup --connect` writes the rule into the bot's instructions. By hand, put it in the workspace's
`AGENTS.md` (or the room file the chat reads): "call `context_bundle` with this
room's name once at the start; if the tool fails, read the files as before".
The room name is the chat title.

## Identity

Every write tool takes `room`, `room_token` and `actor`. Give each writing
chat its token:

1. list the room in `[[permissions.rooms]]`;
2. `seogo token --room <room>` creates the token in the user-level
   `room_tokens_file` (never in the repository);
3. the room's instructions say where to read it (for example "run
   `seogo token --room <room>` and pass the value as `room_token`").

Chats that are not listed get `default_role` (for example read + memory).

## Daily commit

`seogo setup --nightly commit` makes an automation of the connected bot that commits at 23:30 and posts the summary in its Home
Chat; `--nightly push` also pushes every commit of the branch that is not on the remote yet, also those people made. By hand, use an Orca automation instead of the built-in scheduler (keep
`[commit.schedule]` off):

```
command: seogo --workspace <workspace> commit
schedule: daily 23:30
report: run `seogo --workspace <workspace> summary` and post its text to the owner's chat
```

[`seogo summary`](scheduling.md#what-a-person-reads-the-next-day-seogo-summary) also tells of a commit that failed.
With a remote, let the command be `sync --push --yes`: else the summary says every day that the commits are only on this PC.

## Limits and fallbacks

* No hook: if a chat forgets to call `context_bundle`, it reads files the old way;
  the room rule makes the call the first step.
* Bot tool timeouts: `context_bundle` answers in tens of milliseconds once the
  server is warm (first load a few hundred).
* Without Orca the same workspace works with any other adapter; nothing in
  seogo depends on Orca.
