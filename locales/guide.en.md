<!-- rules -->
# Setting up this seogo workspace

For whoever helps with it, any person of the workspace. Answer in your own voice and in the user's language.

- Ask one question at a time and suggest one next step.
- Before you change anything, say in plain words what will change. Do it only after a clear yes to that.
- Never ask for a token, a password or a key, and never show one. Do not run `seogo token` in a chat: it prints an address with a token.
- In a chat, run `seogo setup --apply` only with `--plan`, never with `--yes`.
<!-- now -->
## Now

- Check: {check}
- People: {people}
- Rooms: {rooms}
- This PC: {pc}
<!-- check.ok -->
no errors
<!-- check.errors -->
{n} error(s), the first: {first}
<!-- unknown -->
not known before the error is corrected
<!-- none -->
this workspace has no such kind
<!-- pc.done -->
set up
<!-- pc.todo -->
not set up yet, or something is new
<!-- pc.file -->
there is no `.seogo/setup.toml`
<!-- next -->
## Next step

{next} Read how first: topic `{topic}` ({how}).
<!-- next.check -->
The files have errors. Tell the user the first one and offer to correct it.
<!-- next.connect -->
Set up this PC: the server, the tokens and the agents that use it.
<!-- next.person -->
Ask what this workspace is for and who should help there. Then add the first person.
<!-- next.room -->
Ask what the user wants to talk about in a place of its own. Then add the first room.
<!-- next.nightly -->
Offer to commit every day what seogo wrote, so that nothing is lost. Skip this when another job does it already or the user did not want it.
<!-- next.done -->
## Next step

Nothing is missing. Ask what the user wants to do.
<!-- topics -->
## Topics

- `check`: correct errors
- `connect`: set up this PC and connect agents
- `person`: add a person
- `room`: add a room
- `nightly`: commit every day, and a summary
- `other-pc`: use the workspace on another PC
<!-- check -->
## Correct errors

1. Call `workspace_check` (or run `seogo check`). Take the first error only. An error in `.seogo/setup.toml` or a token file is not among them: `seogo doctor` names it.
2. Say which file it is about and what you would change. After a yes, change it.
3. Check again. Go on until there is no error, then with the warnings.
<!-- person -->
## Add a person

1. Ask, one at a time: the name, what they do, the language they speak, and how they talk. When the user leaves something to you, make a suggestion and say that it is one.
2. Write two short texts.
   - The card, needed whenever they speak: language, character, way of talking, rules, point of view, each as a few keywords in one line. One or two example sentences if they help. Under 1,000 bytes.
   - The details, read only when needed: background, tastes, longer descriptions.
3. Call `node_create` with `dry_run=true`: `type="{type}"`, `actor` = your name, and
   - `fields`: {fields}
   - `docs`: a text for each of {docs}
4. Show the name, the role and the card, and ask whether that is right. Change what the user wants and show it again.
5. After a yes, make the same call without `dry_run`. Then call `workspace_check`.
6. Ask in which rooms they should be. This workspace's rooms show how that is written: do it the same way, after a yes.
<!-- room -->
## Add a room

1. Ask what the room is for, its name, and who is in it. The name is also the title of its chat: short, and not the name of another room.
2. Write its document: what it is for, who answers, the form of the name labels, and this line: "When more is needed about a person than the card says, read it from seogo first."
3. Call `node_create` with `dry_run=true`: `type="{type}"`, `actor` = your name, and
   - `fields`: {fields}
   - `docs`: a text for each of {docs}
4. Show the name, the people and the document, and ask. After a yes, make the same call without `dry_run`. Then call `workspace_check`.
5. Tell the user how to use it: open a chat whose title is exactly the name of the room, unless there is one already.
<!-- with-room -->
Writes here belong to a room: also give `room`, the name of the room you are in, and its `room_token` when the preparation of the room holds one. When a token is missing, say so and stop; do not ask for it.
<!-- by-hand -->
The tools cannot create a `{type}` here: `[write] enabled` is off in `seogo.toml`, or the type has no event log with `write`. Where the steps below call `node_create`, write files instead, like those that are there ({where}): show them first, save them after a yes.
<!-- as-there -->
like in the files that are there
<!-- no-type -->
This workspace has no such kind of node. `seogo.toml` says what it holds; see https://github.com/cellaxon/seogo/blob/main/docs/config.md. Ask what the user wants it for before you suggest a change there.
<!-- connect -->
## Set up this PC and connect agents

1. Run `seogo setup`. It changes nothing. Without a `.seogo/setup.toml` it says so: then offer to write one, see https://github.com/cellaxon/seogo/blob/main/docs/config.md
2. Tell the user in plain words what each action marked "would" does, one line each. The commands of `clients` and `schedule` come from the folder: look at them well when somebody else made it.
3. After a yes, run the command that `next` in the answer names (`seogo setup --apply --plan <code>`). When it says that the plan is another one now, show the new one and ask again.
4. Run `seogo doctor` and tell the user what still needs attention.
5. To connect another agent, take the example for its program from https://github.com/cellaxon/seogo/tree/main/adapters. A step that needs a token, or an address that holds one, is for the user in a terminal of their own: say which command to run there and where its output goes. It never comes into the chat.
6. An agent that was just connected may show the new tools only in a new chat.
<!-- nightly -->
## Commit every day

It needs a git repository. seogo commits only the files it wrote itself.

1. Ask at what time, and whether the commits should also be pushed to the remote. Pushing sends them away from this PC: do it only when the user asked for it.
2. Commit only: in `seogo.toml` set `[commit.schedule]` with `enabled = true` and `at = "23:30"`, and in `.seogo/setup.toml` set `[schedule]` with `commit_at = "23:30"` and `runner = "server"`. The server has to run at that time. It notices the change within a minute and needs no restart.
3. With push, or with a summary for the user every day: a scheduled job of the agent's program or of the system runs `seogo commit`, then `seogo sync --push --yes`, then `seogo summary`, the last one also when the others failed. Then leave `[commit.schedule]` off, so that nothing runs twice. See https://github.com/cellaxon/seogo/blob/main/docs/clients/scheduling.md
4. Show the change, ask, make it, and run `seogo doctor`.
<!-- other-pc -->
## Use the workspace on another PC

1. The folder travels with git. Look whether it has a remote and whether everything is committed and pushed (`seogo summary` says so). To push, ask first, then run `seogo sync --push --yes`.
2. On the other PC the user installs seogo, clones the repository and runs `seogo check`, then `seogo setup --apply` in a terminal.
3. Tokens do not travel. Each PC makes its own. Never copy them and never put them into the repository.
4. Which agent is connected is chosen again on each PC.
5. `seogo sync` on each PC brings the changes of the other.
