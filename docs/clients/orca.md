# Orca

seogo is built for Orca and used in it every day. Orca bots call MCP tools; chats (rooms) keep their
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
the room before an answer, what to do when a tool fails, where `seogo` is for a shell that doesn't find it, and where the panel of the personas is. Open a new chat after that: an open one may not see the tools. See
[connections](../config.md#connections) for the options and what is never written.

A chat for another room: open a new one (**＋** in the row of tabs, then **Claude Code** under the name of the bot) and rename its tab to exactly the name of the room. The bot finds the room by the title that
`orca bot chats --bot <bot>` shows. Or let seogo open it: `seogo setup --open-chat "<room>"` shows the plan, with `--apply` it opens a chat with that name.
On a new computer `seogo setup --open-chats` does this for every room without a chat; in each the bot answers once.
After a [changed name](../config.md#changing-a-name) `seogo setup --tell-chats <number>` tells the open chats of its rooms; in each the bot prepares the room again and answers once.
`seogo doctor` names chats whose title is nearly the name of a room.

A new bot has one of Orca's drawings. While it has, `seogo setup --apply` asks once whether it should have the picture of the first persona of its home room.
Orca has no command for that, so seogo opens the bot's chat, says what to select and shows the path of the picture to paste; it reads `bot.json` and changes nothing
there. `seogo panel bot-picture` does the same later. Without a terminal, so also when an agent runs it, it opens nothing and only says how. (Tried on Windows only.)

By hand:

```sh
seogo --workspace <workspace> serve --http      # or: seogo service install (prints the login-start command)
seogo --workspace <workspace> token             # prints http://127.0.0.1:<port>/mcp/<token>
orca bot tools add http://127.0.0.1:<port>/mcp/<token> --name seogo --bot <bot>
```

`orca bot tools add` takes a URL only (no headers), which is why the token is
part of the path. The server listens on 127.0.0.1 only.

## <a id="the-people-beside-the-chats"></a>The personas beside the chats

In a chat, "make a side panel with my personas" is enough: the bot shows what it would do, asks for your yes and makes this panel (`seogo guide panel`).

seogo can show the personas of the folder in Orca's right sidebar (Orca 1.4.246 or later; tried on Windows only). Choose a room there and click a face: seogo sends that room's chat
a message such as "Ben, can we talk?" and brings the chat to the front.

```sh
seogo setup --panel "Members"            # shows what it would do; any name up to 24 characters
seogo setup --panel "Members" --apply    # asks, then does it. "none" takes it away
```

`seogo setup --apply` asks for a name by itself the first time. Then **you** turn the panel on: in Orca, select **Plugins** in the left sidebar → **Installed** → its name → **Review**, read what it asks for, and
select **Enable plugin**. `seogo setup --apply` offers to open that page, and `seogo panel settings` does it at any time (once the panel is on, it shows the panel instead). It opens the page also when an agent runs it: an agent asks you first, and only the page of the settings opens; nothing is turned on. It uses the link `orca://plugins/...`,
which was tried on Windows only; on macOS and Linux go there by hand when nothing opens. Orca says there that it runs code of its own with your user account. This one runs only the `seogo` it was made with, uses no network and asks for no other
right; seogo never turns it on for you.

- **Rooms.** Choosing a room opens its chat in Orca, and **Open** beside the list does it again. Orca doesn't tell a panel which chat is in front, so the panel doesn't follow when you
  change the chat yourself. A room needs exactly one open chat: `seogo setup --open-chat "<room>"` opens one.
- **Personas.** The list has those of the room; **Everybody** shows the others too. Somebody who isn't in the room is called in another one, after the panel has asked.
- **Sent is not answered.** A chat that is still answering reads the message afterwards. When nobody knows whether a message arrived, the panel says so and doesn't send it again.
  The same persona clicked twice within 10 seconds gets one message.
- **Pictures** are the registered portraits, always the plain face; [expressions](../config.md#expressions) are only for answers in a chat. For others: `--panel-picture "{_path}/avatar.webp"`, with fields of the persona in `{}`. PNG, JPEG and WebP; a PNG or JPEG over 200 KB is
  shown from a small copy in `.seogo/local/faces`, a WebP that large only up to 700 KB.
- **Somebody new** ("make me somebody new", [how](../config.md#somebody-new)) is in the list with their picture as soon as they are registered.
- **Pictures by another agent.** For somebody new the bot can have [the pictures made](../config.md#pictures-by-another-agent) by Antigravity or Codex, when Orca lists it as installed (`orca agent installed`) and you are signed in there. Both were seen to make pictures; a whole persona was made with Antigravity so far. Grok, which Orca can start too, was not tried. Claude draws SVG itself. The bot starts the other agent once for each request
  with `orca orchestration worker-start`, and it closes on its own; one that is too slow, or that you do not want to wait for, it stops with `worker-stop`. It counts against your plan there: with Antigravity we had about 13 pictures before a limit of some hours, and a whole set is 8.
- **Groups** in the list of everybody are the first room of each persona, or a field: `--panel-group team`. Names for its values come from `[maps.team]`.
- **Several bots** in one folder: the panel looks at the chats of the first one that was connected, and a room whose chat is with another bot counts as one without a chat.
- **Without the server** the panel shows what is in the files and says that the server is off and how to start it, also after a click on a face.

The choice and the files are only on this computer, in the [config folder](../config.md): `workspaces/<folder>-<hash>.panel.toml` and `panels/<folder>-<hash>/`. An update of seogo brings
the new files when the server starts. One that you edited stays as it is; `seogo doctor` names it, and deleting it before `seogo setup --apply` brings the one of seogo back.
On another computer the question comes again.

`seogo panel show`, `faces`, `call --room <number> --id <number>` and `open --room <number>` are what the panel runs. They print JSON, and so does `settings`.

## Session start

Orca has no session-start hook for chats. `seogo setup --connect` writes the rule into the bot's instructions. By hand, put it in the workspace's
`AGENTS.md` (or the room file the chat reads): "call `context_bundle` with this
room's name once at the start; if the tool fails, read the files as before".
The room name is the chat title.

## Long chats

When a chat gets too long, the agent program replaces it with a summary. The section in the bot's instructions says what that should keep and that the room is prepared again afterwards. For a bot that runs Claude Code
`seogo setup --apply` also puts two hooks into the bot's own Claude settings, which say the same at the right moment (`--compact-hook off` takes them out and keeps them out; [more](../config.md#connections)).
What a room wants to keep it says [in its document](../config.md#when-a-long-chat-is-compacted).

## Identity

Every write tool takes `room`, `room_token` and `actor`. Give each writing
chat its token:

1. list the room in `[[permissions.rooms]]`;
2. `seogo token --room <room>` creates the token in the user-level
   `room_tokens_file` (never in the repository);
3. the room's instructions say where to read it (for example "run
   `seogo token --room <room>` and pass the value as `room_token`").

Chats that aren't listed get `default_role` (for example read + memory).

## Daily commit

`seogo setup --nightly commit` makes an automation of the connected bot that commits at 23:30 and posts the summary in its Home
Chat; `--nightly push` also pushes every commit of the branch that isn't on the remote yet, also those people made. By hand, use an Orca automation instead of the built-in scheduler (keep
`[commit.schedule]` off):

```
command: seogo --workspace <workspace> commit
schedule: daily 23:30
report: run `seogo --workspace <workspace> summary` and post its text to the owner's chat
```

[`seogo summary`](scheduling.md#what-a-person-reads-the-next-day-seogo-summary) also tells of a commit that failed.
With a remote, let the command be `sync --push --yes`: else the summary says every day that the commits are only on this computer.

## Weekly look

`seogo setup --weekly on` makes an automation that says in the Home Chat what somebody should look at, Mondays at 9:00 (`--weekly-at "fri 18:00"` for another time). It has a precheck: in a week with nothing no agent is started.
`--weekly off` removes it ([what it looks at](scheduling.md#once-a-week-what-somebody-should-look-at)).

## Several computers

**Say it in the chat:** "I want to use my other computer, too." The bot looks for itself what is there already and gives you one step at a time. This section is the whole of it, to read.

**Recommended: your bot stays on one computer, with its folder and seogo, and can start work on the others.** Its chats can be continued there, too. You connect the computers with [Orca's remote connection](https://orca.dev/docs/remote-servers) (Remote Orca Servers).
Computers that each have a folder of their own, with a repository of its own, are fine as they are.

Why one computer:

- **One server writes.** There is nothing to merge between computers, there are no conflicts between them, and nobody waits for the next sync.
- **Everything is there.** [Private memories](../config.md#private-memory) are never in git, so a second copy of the folder doesn't have them.
- **The bot stays whole.** Its chats, items and automations are kept by Orca, not in the repository, so they don't travel with it.

How:

1. Set up the bot and the folder on one computer, as in [Start in Orca](../../README.md#start-in-orca).
2. All computers need the Orca desktop app and a private way to each other: [Tailscale](https://tailscale.com), which Orca recommends, or the same network.
3. **So that the bot can hand out work:** make an access link in Orca on the other computer, and add it as a server on the computer with the bot ([the steps](https://orca.dev/docs/remote-servers#recommended-desktop-app--tailscale)).
   Then ask the bot to start the work there ([how agents do that](https://orca.dev/docs/cli/orchestration#federated-workers-optional)).
4. **If you also want to control the bot's computer from the other one**, connect the other way too: a second link, made on the computer with the bot and added on the other.
   The bot then also shows in Orca on the other computer, and its chats can be continued there. (Tried with two Windows computers.)

An agent on the other computer needs the project it works on, as a clone of its own that is added to Orca there, and its agent program installed and signed in there.
It needs neither the folder of the bot nor seogo nor a bot: the bot tells it what it has to know.

What to know:

- **An access link is like a password.** Whoever connects with it can use the files and terminals of the computer that made it; connected both ways, each computer can use those of the other.
  Connect only computers of your own, and never open the port of Orca to the internet.
- **The computer with the bot must be on, awake and online, with Orca running**, and so must the other one while an agent works there. On Windows, keep the Orca app open.
- **Nothing to open for seogo.** Its server listens on 127.0.0.1 only, and the bot reaches it because it runs on the same computer. An agent on another computer doesn't reach the tools by that address.
- **The connection is beta**, says Orca.
- **One computer is one copy.** Make [backups](../config.md#backups).

**When no computer can stay on, or you must work offline**, give each computer a copy of the repository instead: `seogo sync` brings the copies together, and the server can
[fetch what the others pushed](../config.md#receiving-from-other-pcs) by itself. Each computer then has a bot and chats of its own.

### See how it looks there

Ask in the chat: "Show me how this looks on my other computer." The bot needs the connection from step 3. A bot that was connected before 0.7.0 needs `seogo setup`, then `seogo setup --apply`, once.

- **Web pages need nothing more.** The bot has the page started there, opens it in Orca's browser on that computer, clicks, and shows you the picture.
- **For desktop programs a helper can live there,** a second bot, if you want one. Your bot proposes it, and you press `Create bot`. It starts programs there, looks at their windows and sends pictures back. You only talk to your own bot.
- **One of your personas can go along with the helper,** if you want. Say "send Ben to my laptop", or choose when your bot asks. In its own chat the helper then speaks with you as Ben, with the name label and the small face. What goes along is the text that says how Ben speaks, the label, the languages and that face, and your bot says so and asks before it sends them; you can leave the face out. No memories go along, nothing that is written down about you, and no rules of your rooms.
  **What you tell Ben there comes back.** What you say about yourself, decide or ask to remember waits in a file in the helper's folder on that computer, and your bot writes it into the memories here: with the answers of the helper and, if you want, once a day by itself. That is an automation of the helper in Orca, and with nothing to tell it starts no agent. Say "no longer once a day" to end it. When the computers are connected only one way (without step 4), Orca here may ask you each time, until you allow it in `Settings → Bots → Messages from other computers`. Talk about health, money or family goes only to the [private place](../config.md#private-memory); while you have not agreed to one, your bot asks you and the line waits. A line leaves that file only after your bot has written it or told the helper to leave it out, and the last 20 that aren't private stay there, so that Ben still knows them. Say so when something should not be passed on.
  What the helper may do stays the same, whoever it speaks as. "Send Sora instead" and "Ben can come home" are enough to change it. The helper first hands over what still waits; while it can't, nothing is deleted there. What you said stays visible in that chat of the helper; begin a new one when the next persona should not see it. After you changed the text or the face of somebody who is there, ask to send them again.
  The picture in Orca's list of bots is another one: you set it in the settings of that bot.
- **What it does only after your yes:** install, delete or change what was there before, commit, push, publish or send, sign in, change settings, use, picture or close a window you had open, and take the pointer or the keyboard. Otherwise it works in windows in the background; some programs come to the front when they start.
- **These are written instructions that the helper follows, and no lock.** It works with your user account on that computer and could do there what you can do. Have one only on a computer where that is fine, and keep what it must never touch somewhere else.
- **Pictures** come as files when the computers are connected in both directions (step 4), else through Orca's browser.
- **To remove it,** ask it through your bot to stop what it started, then remove the bot in Orca. seogo has no command for it.

Tried with Windows computers only. While that computer is locked, the helper works in the background and never takes the pointer or the keyboard (tried for 25 minutes). It must not go to sleep.

## Limits and fallbacks

* The panel of personas needs Orca on the same computer as the folder and seogo; it isn't for a paired host. With [several computers](#several-computers), use it on the one with the bot.
* No hook at the start of a chat: if it forgets to call `context_bundle`, it reads files the old way;
  the room rule makes the call the first step.
* Bot tool timeouts: `context_bundle` answers in tens of milliseconds once the
  server is warm (first load a few hundred).
* The folder isn't tied to Orca: the files, the server and the command line are
  the same without it. The one command to connect, the chats of rooms, the panel and `--nightly`
  are only for Orca, and other tools aren't fully tested: [what works where](README.md#what-works-where).
