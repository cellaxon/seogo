<!-- start -->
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
- Keeper: {keeper}
<!-- check.ok -->
no errors
<!-- check.errors -->
{n} error(s), the first: {first}
<!-- unknown -->
not known before the error is corrected
<!-- nobody -->
nobody chosen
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

- `about`: what this is and what it is for
- `daily`: how to use it day by day
- `where`: where things are in the folder
- `check`: correct errors
- `connect`: set up this PC and connect agents
- `person`: add, change, rest or remove a person
- `room`: add, change or close a room
- `members`: who is in which room
- `rules`: rules, and how people talk
- `memory`: what is remembered
- `personal`: when a person is asked something about themselves that is not written down
- `photos`: portraits, references and other pictures of people
- `keeper`: who keeps the workspace, and handing that over
- `care`: committing, pushing, taking back, new versions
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
5. A chat belongs to the room when its title is exactly the name of the room. Offer to open one: run `seogo setup --open-chat "<name of the room>"`, say what it would do, and after a yes run the command that `next` names. When no agent program is connected with seogo, the user opens the chat.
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
5. An action marked "choose" means that no agent program is connected yet. Ask the user which of the `targets` should answer from this folder, and in which language its instructions should be. Then run `seogo setup --connect "<client>=<name>" --lang <en or ko>`, show that plan and go on with step 3. When there are several `rooms`, ask which one the main chat is and add `--home-room "<room>"`. When the user wants none, use `--connect none`: then nobody asks again.
6. To connect another agent, take the example for its program from https://github.com/cellaxon/seogo/tree/main/adapters. A step that needs a token, or an address that holds one, is for the user in a terminal of their own: say which command to run there and where its output goes. It never comes into the chat.
7. An agent that was just connected may show the new tools only in a new chat.
<!-- nightly -->
## Commit every day

It needs a git repository. seogo commits only the files it wrote itself.

1. Ask at what time, and whether the commits should also be pushed to the remote. Pushing sends them away from this PC, and with them every other commit of this branch that is not on the remote yet, also those people made. Say so, and do it only when the user asked for it.
2. Commit only: in `seogo.toml` set `[commit.schedule]` with `enabled = true` and `at = "23:30"`, and in `.seogo/setup.toml` set `[schedule]` with `commit_at = "23:30"` and `runner = "server"`. The server has to run at that time. It notices the change within a minute and needs no restart.
3. With push, or with a summary for the user every day: when an agent program is connected with seogo, run `seogo setup --nightly push` (or `commit`, without a push), show the plan, and after a yes run the command that `next` names. Without one, a scheduled job of the agent's program or of the system runs `seogo commit`, then `seogo sync --push --yes`, then `seogo summary`, the last one also when the others failed. Then leave `[commit.schedule]` off, so that nothing runs twice. See https://github.com/cellaxon/seogo/blob/main/docs/clients/scheduling.md
4. Show the change, ask, make it, and run `seogo doctor`.
<!-- other-pc -->
## Use the workspace on another PC

1. The folder travels with git. Look whether it has a remote and whether everything is committed and pushed (`seogo summary` says so). How to push: topic `care`.
2. On the other PC the user installs seogo, clones the repository and runs `seogo check`, then `seogo setup --apply` in a terminal.
3. Tokens do not travel. Each PC makes its own. Never copy them and never put them into the repository.
4. Which agent is connected is chosen again on each PC.
5. `seogo sync` on each PC commits what is there and merges the changes of the other. The first time, say so and ask.
<!-- about -->
## What this is

Explain it in two or three sentences of your own, then ask what the user wants to do. The facts:

- An agent forgets what it learned when a conversation ends. seogo keeps rules, people, memories and other texts as plain files in one folder, and gives them to every agent that is connected, on any program.
- So each conversation starts from the same texts, and what is learned in one is there in the next.
- A room is a place to talk: who is in it and which rules hold. An agent gets the texts of a room before it answers there, and then answers as one of its people.
- The files belong to the user. They can be read and changed with any editor, and with git they have a history and travel to other PCs. seogo sends nothing anywhere by itself.
- When the user asks for more: https://github.com/cellaxon/seogo
<!-- where -->
## Where things are

The folder is `{root}`. Name only what the user asked about.

{places}

What belongs to this PC alone (locks, the log of writes) is in `.seogo/local/` and stays out of git. Tokens are outside the folder.
<!-- where.type -->
- `{type}`: {where}
<!-- where.memory -->
- memories: {where}
<!-- where.wiki -->
- wiki: {where}
<!-- where.resources -->
- pictures and other files that belong to somebody: listed in {where}
<!-- where.config -->
- what is read and who may write: {where}
<!-- daily -->
## Using it day by day

Say what fits the user, with one or two examples in your own words. Things to ask for:

- "What did we decide about the logo?": the people here look into their memories first.
- "Remember that we meet on Tuesdays.": it is written down and is there in the next conversation, in every program.
- "Sora, what do you think?": who is called answers. Without a name, the one who answers first in the room does.
- "Add somebody who knows about taxes.", "Make a room for the move.", "Put Sora into that room.": topics `person`, `room`, `members`.
- "Talk to me more politely.": topic `rules`.
- "What was written today?": `seogo summary`.

Each room is a chat of its own, with the name of the room as its title.
<!-- members -->
## Who is in which room

1. To look: `node_get` with `type="{type}"` and `fields=["{field}", "status"]` lists everybody. Who rests or has left takes no part.
2. To move somebody: `node_update` with the person's `id`, `dry_run=true`, `actor` = your name, and `fields` with `{field}`. {how}
3. Say in one line who goes where. After a yes, make the same call without `dry_run`, then call `workspace_check`.
4. {first}
5. A chat that is open already knows the old list until its room is prepared again. Say so.
<!-- members.list -->
It takes the whole list of room ids and replaces the old one: to add a room, give the old ones too; to move somebody, leave out the old one. The answer says under `lists` what was added and removed.
<!-- members.one -->
It takes one value, so somebody is in one room at a time.
<!-- members.first -->
Who answers first in a room when nobody is called: `node_update` of the room with `{first}`, the ids in that order. Only somebody who is in the room counts.
<!-- members.first-none -->
Who answers first when nobody is called is not in the room's record here; look at `[[bundles.cases]]` in `seogo.toml`.
<!-- members.by-hand -->
## Who is in which room

The tools cannot change that here: no field of a person names the rooms, or writing is off. Look at how it is written in the files that are there ({where}). Show the change first, save it after a yes, then call `workspace_check`.
<!-- rules -->
## Rules and ways of talking

First find out which one the user means.

- **How one person talks**: {person} A person's card counts in every room.
- **What holds in every room**: {common}
- **What holds in one room**: {attached}
- **A new rule**: {new}

Show the old and the new line, and say for whom it holds. After a yes, write it and call `workspace_check`. Keep a rule short: agents read it before every first answer. A rule that is needed only now and then belongs into a text that is read when needed.

An open chat has the new rule after its room is prepared again.
<!-- rules.person -->
change the card of that person, `node_update` with `docs`. Send the whole text with only that line changed.
<!-- rules.person-file -->
change only that line of the card in the person's files ({where}).
<!-- rules.new -->
no tool makes one. Where the rules are ({where}), add one in the same form as the others. Then attach it: to one room as above, or to every room in `rules` of every `[[bundles.cases]]` of the bundle for a room in `seogo.toml`.
<!-- rules.common -->
the rules {names}. {how}
<!-- rules.common-none -->
no rule is set for every room; see `rules` in `[[bundles.cases]]` of `seogo.toml`.
<!-- rules.attached -->
the room's own list: `node_update` of the room with `{field}`, the whole list of rule ids. There are {names}. Suggest what fits the purpose of the room and say why in a few words.
<!-- rules.attached-file -->
the room's own list `{field}`, in the files of the rooms ({where}). There are {names}. Suggest what fits the purpose of the room and say why in a few words.
<!-- rules.attached-none -->
rooms have no list of their own here; the `[[bundles.cases]]` of `seogo.toml` say which rules a room gets.
<!-- rules.tool -->
Change the text with `node_update` (`type="{type}"`, `docs` with {docs}).
<!-- rules.file -->
Change the text in its file ({where}).
<!-- memory -->
## What is remembered

- Written down is what will be needed again: decisions, promises, what the user likes, facts that changed. Not every conversation, and never a password or a token.
- To find something: `memory_search` with a word, or `memory_list` for one person.
- To write: first look whether it is there already. Then `memory_add` with the person's `id`, one fact in one line, with the real date. Say in one line what you wrote.
- When something is wrong or out of date: `memory_update` with the memory's `id`. When it should not count any more: `memory_forget` with a reason. The old text stays in the files, so tell the user when it was a secret: it then has to be removed from the files and from git by hand.
- A memory belongs to a person. The others can find it, too.
<!-- memory.none -->
## What is remembered

Memories are off in this folder: `seogo.toml` has no `[memory]` that can be written. Ask whether the user wants them and show the change first: https://github.com/cellaxon/seogo/blob/main/docs/config.md
<!-- personal -->
## When a person is asked something about themselves that is not written down

Where they live, what they like to eat: one rule says what they do then. {now}

1. Ask which of three the user wants. Decide on something that fits the profile, answer and remember it (`invent`, for made-up people); ask the user before anything is decided (`ask`); say that they do not know (`unknown`). For real people suggest `unknown`: nothing about a real person may be made up. `invent` needs a folder where memories can be written.
2. {how} Take the text of the choice from below as it is.
3. When `[memory]` in `seogo.toml` has `allowed_tags`, add `personal`.
4. Only for some rooms, when the user asks for that: take the rule out of `rules` of the bundle for a room and attach it to these rooms (topic `rules`).

{memories}

{texts}
<!-- personal.kept -->
To see only what was decided this way: `memory_list` with `tag="personal"`, and with `id` for one person. To remove it: show what goes, and after a yes call `memory_forget` for each.
<!-- personal.not-kept -->
Nothing can be written down in this folder, so `invent` is not among the texts. When memories are turned on (topic `memory`), choose again: the other two texts are different then.
<!-- personal.there -->
It is in the rule `{name}`.
<!-- personal.missing -->
This folder has no such rule yet.
<!-- personal.change -->
Replace the text of the rule `{name}`. {how}
<!-- personal.add -->
Where the rules are ({where}), add a rule `personal` in the same form as the others, and put `personal` into `rules` of every `[[bundles.cases]]` of the bundle for a room in `seogo.toml`. Show it first, save it after a yes, and call `workspace_check`.
<!-- personal.no-rules -->
The rooms of this folder have no rules attached. Put it into the text that agents always read (e.g. `AGENTS.md`). Show it first and save it after a yes.
<!-- care -->
## Keeping it safe

- **Committed?** `seogo summary` says what was written and whether it is committed and pushed. `seogo commit` commits what seogo wrote; say so first. Every day by itself: topic `nightly`.
- **Pushed?** Pushing sends the commits away from this PC. `seogo sync` commits and merges the changes of other PCs, so ask before the first one too. Show from the `push_plan` in its answer what goes where. The push is a clear yes of its own, not part of another one. After it run `seogo sync --push --plan <code>`: only what you showed is pushed.
- **Taking something back**: say which change you mean and show it (`git diff` or `git log -p` for the file). After a yes, write the old text or value again with the same tool as before, so that what came later stays.
- **Is all well?** `workspace_check` looks at the files, `seogo doctor` at this PC.
- **A new version**: this one is {version}. The releases are at https://github.com/cellaxon/seogo/releases. seogo does not look for one by itself. The user installs it and restarts the server in a terminal of their own.
<!-- photos -->
## Pictures of people

{now}

**Next:** {next}

One question at a time. "Skip" goes on to the next step or person; do not ask for that again in this chat. The user may stop at any time, or choose another step first. After each step ask for this topic again: it reads from the folder what is done and what is left. Every call that writes has `actor` = your name, also with `dry_run`.

**The files.** The user puts them into `{folder}/<name>/` of this workspace, one folder for each person. seogo makes no pictures and converts none.
- Somebody made up: offer to write a description from their card, for the picture program that the user has, and name the paths of the references. The user puts the results into the folder.
- A real person: only pictures the user already has. Do not suggest making any.
- Never help with a revealing picture of somebody who looks like a minor.

**Portrait**, the one picture that shows the person. List the files with numbers and ask for one number. That number is the yes: call `resource_register` with the person's `id`, `kind="{portrait}"`, `{portrait_file}` = the file. To change it, do the same: the old one is archived, and `resource_update` with its `id` and `status="active"` brings it back.

**References**, what new pictures are made after: the face, the whole body, the clothes. They are only for somebody who has new pictures made: ask that first, once for everybody. Then ask for one or more numbers. One `resource_register` for each, with `kind="{reference}"`, `{reference_file}` = the file, and in `text` what it shows.

**Extra photos**, all others. The files stay where they are.
1. `resource_register` with `id`, `kind="{photo}"`, `path` = the person's folder, `dry_run=true`. Tell the number (`would_register`) and the `size`, and ask. The portrait and the references may be among them.
2. {git}
3. After a yes the same call without `dry_run`. When `left` is more than 0, call it again.
4. When the user wants to find them by scene: `resource_update` with `ids` and `fields`, or in step 1 a pattern such as `{folder}/<name>/*cafe*` with `fields`.{lists}

**Any time**: show one with `resource_list` (`id`, `kind="{photo}"`, `pick=1`, and `where` for a scene). Take one out of the list with `resource_delete`; its file stays.
<!-- photos.settings -->
## Pictures of people

`seogo.toml` has no place for all of them yet. There is: {there}. Say in one sentence what is added: one portrait for each person, references for making new pictures, and extra photos. After a yes put these into `kinds` of `[resources]` (with `registry = "resources.jsonl"` when there is no `[resources]`), written like the entries that are there:

```toml
{kinds}
```

A kind that already does one of these jobs keeps its name: give the one for portraits `single = true` instead of adding another. A list (`[[resources.catalogs]]`) with the same name needs another name first. Then call `workspace_check` and ask for this topic again.
<!-- photos.git-apply -->
the rule that keeps {n} files out is in `.seogo/setup.toml` already. What is left is that the user runs `seogo setup --apply` once in a terminal (`seogo setup` without anything only shows what it will do). `seogo commit` leaves the files out already. Say it in one line and go on with the next step.
<!-- photos.portraits -->
- Portrait: {value}
<!-- photos.references -->
- References: {value}
<!-- photos.extra -->
- Extra photos: {value}
<!-- photos.gone -->
- Registered, but not on this PC: {value}
<!-- photos.waiting -->
- Not registered yet: {value}
<!-- photos.git-wrong -->
- Git: {value}
<!-- photos.all -->
everybody has one
<!-- photos.without -->
{n} of {of} people have one. Without: {names}
<!-- photos.more -->
{names} and {n} more
<!-- photos.count -->
{n}, of {people} people
<!-- photos.folder -->
`{folder}`: {n} files, {size} ({names})
<!-- photos.off -->
writing is off here (`[write] enabled` in `seogo.toml`), so nothing can be registered.
<!-- photos.next-git -->
git treats files otherwise than `seogo.toml` says, see above. Explain it and offer to correct it.
<!-- photos.next-portrait -->
the portrait of {name}.
<!-- photos.next-reference -->
references of {name}, if the user wants to have new pictures made. Otherwise skip them for everybody.
<!-- photos.next-extra -->
the extra photos that are not registered yet.
<!-- photos.next-done -->
nothing is missing. Ask what the user wants to add or change.
<!-- photos.no-git -->
This folder is in no git repository. The files are on this PC only: tell the user to keep a backup.
<!-- photos.git-ask -->
Before the first ones ask once whether they should go into git. Recommend no: git keeps every version for ever. Then they do not come to other PCs and need a backup of their own; say so in one line (`[resources.mirror]` can copy them to another drive). The answer goes into `seogo.toml`, into the entry of the kind `{photo}`: `local_only = true` for no, `local_only = false` for yes. For no also add to `.seogo/setup.toml`: `[[resources.tracking]]` with `path = "{folder}/**"` and `store = "exclude"`. `seogo commit` leaves them out from then on; so that `git add` does too, the user runs `seogo setup --apply` in a terminal: it shows the change first and asks. Without `--apply` it only shows it; there is no other option for that.
<!-- photos.git-out -->
They stay out of git: they do not come to other PCs and need a backup of their own.
<!-- photos.git-in -->
They go into git with the next commit.
<!-- photos.import -->
5. A list that something else keeps ({lists}): `resource_register` with `catalog` = its name and `kind="{photo}"`, without `id`, registers what it names. Files and list stay as they are.
<!-- keeper -->
## Who keeps this workspace

{now}

The keeper answers questions about the workspace and changes it for the user. It can be any person, and nothing in their own files changes: they keep their voice and their work.

1. Say who hands over to whom, and that the voice and the work of the new one stay as they are.
2. {how}
3. From the next answer on the new keeper does it. Ask whether the old one should stay as before (suggest this), rest or leave (topic `person`).
4. Back again works the same way. Who rests has to be woken first, who left has to come back first.

The keeper cannot leave before somebody else took over.
<!-- keeper.is -->
Now it is {name}.
<!-- keeper.nobody -->
Nobody is chosen, or the one who was chosen cannot do it now. Until then the one who answers first in the room does it.
<!-- keeper.tool -->
Call `workspace_keeper` with the `id` of the new one, `actor` = your name and `dry_run=true`. Show it, and after a yes make the same call without `dry_run`.
<!-- keeper.file -->
No role here may use `workspace_keeper`. After a yes, write `keeper = "<id>"` under `[persona]` in `seogo.toml`, then call `workspace_check`.
<!-- change -->

## Change, rest, leave

Always `dry_run=true` first, then a yes, then without it.

- Another name, role or text: `node_update` with `fields` or `docs`. A text is sent whole. {renamed}
- Pause: `node_suspend`, and back with `node_resume`. Not every kind can pause.
- Leave, or close a room: `node_end` with a `reason`. Files and memories stay, and `node_restore` brings it back. When the answer asks for a confirmation, tell the user what it needs; never confirm for them.
<!-- change.by-hand -->

## Change, rest, leave

The tools cannot do it here. Show the change in the files ({where}) first, save it after a yes, then call `workspace_check`.

- Another text: change it in its file. {renamed}
- {how}
<!-- change.log -->
Everything else is a new line at the end of `{file}`, in the form of the lines that are there: today's date, the same `id`, and as `{field}` {ops}. Old lines stay as they are.
<!-- change.log-update -->
{op} with only the fields that change
<!-- change.log-suspend -->
{op} for a pause
<!-- change.log-end -->
{op} with a `reason` for leaving or closing
<!-- change.files -->
Another name or role, a pause or leaving: do it as the files that are there show it.
<!-- change.person -->
With a new name, also change it in the heading of the card and of the details, and in `aliases` when there are some. A person's memories stay with them.
<!-- change.room -->
After a new name the title of its chat has to be changed, too: the user does that in the agent's program. Until then `seogo doctor` names it only when both are nearly the same. Before a room is closed, say who is in it. When its card names the keeper, let another room do that first: `keeper = true` in `[[bundles.cases]]` of `seogo.toml` says which one.
