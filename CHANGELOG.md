# Changelog

All notable changes. Versions follow [docs/compatibility.md](docs/compatibility.md).

## Unreleased (0.4.1)

### Agents know what a picture shows

- **A registered picture has a description that agents write when they first look at it**, with the day and who looked (`checked`, `checked_by`).
  `resource_list` says which pictures have none or changed since (`describe`), and how to go on (`next`), so an agent neither guesses from a file name
  nor opens the same picture each time. A picture with a description is shown by a line in the answer, without opening it, and `next` says so also in a folder with older rules. `resource_update` has `add`, `checked` and `expect_sha`; a checked description is not
  written over unread, and `history = true` shows the ones before. See [config.md](docs/config.md#resources).
- **Pictures are found by words**: `text` in `resource_list`, and `describe` for those without a description. This works also on a PC that has the
  registry but not the photos.
- `resource_register` takes descriptions and their checks from a catalog.
- **Changed:** `node_search` without `type` no longer lists registered files, because thousands of photos hid the people and the wiki. It says how many match.
- New folders have a rule on pictures in their common rules. **Change to make in a folder you have:** seogo does not change your rules; ask for
  the guide of pictures (`workspace_guide`, topic `photos`), which shows the rule and offers to add it.

### Registered files go into git

- **`seogo commit` also takes files that are only registered, when their kind has `local_only = false`.** Before, a person had to add them with
  `git add`. It takes the file as it was registered and nothing that lies next to it, in commits of their own, and `registered` in its answer says how
  many, how big and the first names. Change to make: when such files should not go into git, set `local_only = true` or leave it out. See
  [config.md](docs/config.md#resources).
- It leaves out what somebody is taking out of git (`git rm --cached`), and every registered file with the name of one that holds secrets (`.env`, `*.key`), and says why.
- What `resource_register` says of git (`git`) is in the answer to a repeated request (`request_id`) too.

### Fixed

- **One missing file stopped every read.** When `seogo.toml` named a file that was not there (yet), or was being changed itself, the error took the place
  of everything the server had loaded, and each read was refused as `invalid_argument` with a hint about the tool's input, until a whole reload
  had succeeded. Now reads go on with what was loaded before and say so (`snapshot_stale`, `snapshot_error`), a file that is away for a moment is
  looked for again, and the error (`unreadable`) says which file is missing and where it is named. Writes wait until it is put right.
- A file that another program held while a server loaded the workspace kept every write refused after it was free again, until somebody changed
  a file. The server now tries again by itself, after 3 seconds and then less often.
- `absolute_path` in `resource_list` and `resource_get` began with `//?/` on Windows, which not every program opens. All answers have the plain path now.
- Two files (or folders) of one source whose names give the same id became one node, and one hid the other without a word. `seogo check`,
  `workspace_check`, `seogo doctor` and the answer of `node_get` now name both places. Several sources that make one node on purpose are not named.
- `seogo commit` left out what seogo wrote into a file with both kinds of line end (LF and CRLF), every time again, although a person had committed
  the file and git called it clean (with `core.autocrlf = true`, the default of Git for Windows). The audit log notes one more hash for such a
  file (`before_lf`). What was written before this version is taken once the file is committed by hand.
- With `[schedule] runner = "os"` on Windows the task of the daily commit had only the folder's name (`seogo-commit-<folder>`), so a second
  workspace in a folder of the same name got none, and `seogo setup` called it set up. The name now ends with a hash of the path, like the
  task of the server. A task with the old name counts for the workspace it commits and is not made twice. **Change to make:** run
  `seogo setup --apply` once on each PC with such a task; until then `seogo doctor` says `schedule` is not confirmed.
- When another program had a file open at the moment a server read its own latest writes again, the server took the file for deleted and showed
  the workspace without it until the next check. Now it shows what it wrote.

## Unreleased (0.4.0)

In development; it reports itself as `0.4.0-dev`. Going back to 0.3.1:
[compatibility.md](docs/compatibility.md#going-back-from-040-to-031).

### Writes can be answered before they are in the files (off by default)

- `[accept] mode = "async"` in the local config: the HTTP server answers `memory_add`, `memory_update`,
  `memory_forget`, the five wiki writes and the writes of nodes and resources when they are in a log on disk, and puts them into the files after 10 minutes without a call, at the
  latest after 30 minutes. Reads see them at once; `file_read` and `file_find` mark such a file with `unsaved`. A killed server loses none and saves none twice. See
  [write-guarantees.md](docs/write-guarantees.md#writes-that-are-answered-first).
- `seogo flush` and the tool `workspace_flush` (listed only with this setting) save what waits now. `seogo commit`, `seogo sync` and
  every command that writes do so by themselves. What cannot be saved makes `commit` and `sync` end with exit code 1;
  `sync` then stops before the pull.
- When someone else changed a wiki page meanwhile, changes of different lines are put together, a few seconds after the change. For the same lines their file stays,
  and seogo's text is kept aside until the new tool `write_resolve` (listed only with this setting or when there is one) settles it.
  The local config's `[hooks] on_conflict` can tell somebody.
- Big files, files that are no text, purges and a change of the keeper are answered when they are saved: `status` says `accepted` or `saved`
  ([the table](docs/write-guarantees.md#writes-that-are-answered-first)).
- A file that another program has open delays only its own writes. They are saved about 2 seconds after it is closed;
  `seogo flush` and `seogo doctor` name the file meanwhile.
- An accept log that is not there, or not whole, is an error everywhere and not an empty one. `seogo flush --accept-loss` goes on
  without it.
- `seogo call` without a server takes up to 30 seconds to save what a killed server left, not a part of one call's limit. When that
  cannot be done, the error no longer says that the request will never be written: an earlier try with its `request_id` may count.
- A server that starts while a command saves those writes begins to answer first when the command is done, not only after a restart.
  Until then `/health` and `seogo doctor` say `starting`.
- `seogo flush`, `commit` and `sync` wait for as long as saving gets on, also when one transaction takes minutes on a hard disk, and say
  once a minute how much is left.
- `seogo summary` counts an answered write on the day of its answer, says how many wait, and lists under what to look at those that should be saved by now and those that were
  kept aside. The wiki log has the time of the answer, not of the saving.
- On Linux and macOS saving flushes each folder once for a whole batch, not once for each file: ten new pages take 33 flushes to disk instead of 81 (counted on Linux; nothing was measured or tested on macOS).
- `seogo call write_resolve` without `keep` only looks, so it saves nothing first.
- While a git works or left its `index.lock`, nothing is saved; after a minute the answers (`storage_warning`) and `/health` say so.
- Before going back to an older seogo run `seogo flush --stop`, settle the conflicts it names, and
  remove `[accept]` from the local config and `[files]`, `[[resources.catalogs]]` and the other new settings from `seogo.toml`: 0.3.1
  refuses them. All of them are in [compatibility.md](docs/compatibility.md#going-back-from-040-to-031).
- `seogo migrate` and `seogo export` stop and name `seogo flush` while answered writes of either workspace are not in the files.
- Without the setting nothing changes, except that `memory_add` to an owner with many entries is faster: files that did
  not change are no longer read again to find a duplicate.

### Undo a write

- New tool `workspace_undo`: give it the `request_id` in the answer of a write, and a new write puts back what was there before. What the write made is
  archived, not deleted. When somebody changed the same thing since, it is refused and nothing changes. Without `id` it lists the last writes of the room.
  Photos registered in one call go back together, and a portrait gives way to the one before it. An undo is checked, approved and logged like any write and can be undone itself. For 7 days, on the PC that made the write. See
  [write-guarantees.md](docs/write-guarantees.md#undoing-a-write).
- To make that possible seogo keeps the old texts of its writes on this PC, outside the workspace: at most 7 days and 64 MiB. An answer has
  `undo_note` when its write cannot be undone (a purge, a file that is no text or too big, a text that looks like a secret).
- The answer of every write now has a `request_id`, also when the caller gave none. Before, only `seogo call` and stdio servers added one. A number that
  seogo made up is for the undo only: sent as the `request_id` of a request it is refused.

### The memory search finds similar entries when nothing matches exactly

- When no entry holds every word as written, `memory_search` and `seogo memory search` now look for similar ones:
  other Korean particles and verb endings, other spacing, most words of a question, and loan words in
  Hangul or Latin letters. Of 116 made-up Korean questions they find 109 instead of 56.
- Such an answer has two new fields, `similar: true` and `note`. A search that found something before gives the same
  answer as before, in the same order and without these fields.
- **A script that takes an empty answer to mean "not known"** should look at `similar` too.
- A search without an exact match takes longer, about 0.1 seconds with 10,000 entries.

### A first person

- `seogo init` puts a first person (Seorangi, a librarian cat), a first room and a few rules into a folder that has no people,
  in English or Korean, when you want them. New people and rooms can then be made with the write tools. In an empty folder
  `personas` is now the proposed answer to "What is this folder?".
- The questions of `seogo init` can be answered with options (`--preset`, `--starter`, `--lang`, `--access`, `--personal`, `--rooms`,
  `--confirm`, `--memory`, `--port`). A script that pipes answers into `seogo init` for `personas` meets new questions, the
  language, the first person and personal details: use the options instead. An unknown layout or memory backend is now an error.
- `seogo init` asks what people do when they are asked something about themselves that is not written down: decide and remember
  it, ask you, or say that they do not know. The answer is a rule for every room (`rules/personal`). See
  [config.md](docs/config.md#persona).
- The people of a new folder live in a world: the background everybody shares. Choose one of five samples (a small company, a school,
  a seaside village, a made-up kingdom, a ship among the stars), tell your own, or skip it (`--world`, `--world-name`,
  `--world-facts`, `--user`, `--call`). It is a type `world`, a rule for every room that says when to read it, and memories.
- The first interview: in the first conversation the keeper offers to ask at most six questions (what the folder is for, the
  world, who you are, people, rooms, personal details), shows a summary and writes it down after your yes. It is offered at most
  twice, and never again after a no. `seogo init` asks whether to settle this there or now. New topics `interview` and `world` of
  `workspace_guide` and `seogo guide`; the samples can be used in a folder that is there already, too.
- `seogo init` asks again after a wrong answer, writes the time zone of the PC into `utc_offset_hours` (it was 0), and with
  `--rooms` lets the first room write too.
- Fixed: `seogo init` emptied a `.gitignore` that is not UTF-8. Now it only adds its lines, and stops at one in UTF-16.
- `seogo init` writes `seogo.toml` last and takes back what it wrote when a step fails, so it can be run again.

### Connect a bot

- `seogo setup --connect "orca=<bot>"` gives an Orca bot the tools of the workspace and a section in its instructions that says how to answer
  as the people of the folder. `seogo setup --apply` on a terminal asks which bot; `--connect none` takes it back and stops the
  question. The choice is kept on this PC. See [config.md](docs/config.md#connections).
- `seogo setup --nightly commit` (or `push`) makes a daily job of the bot that commits what seogo wrote and posts the summary. `push` also
  sends every commit of the branch that is not on the remote yet, also those people made.
- `seogo setup --open-chat <room>` opens a chat with the name of the room, unless there is one. `seogo doctor` checks the tools and the
  section of a connected bot, and names chats whose title is nearly the name of a room.

### Memories without an owner

- `seogo check`, `workspace_check` and `seogo doctor` warn about active memories whose owner is not there any more, e.g. because
  its id was changed, and say how to get them back. Before, they were missing from every bundle and nothing said so.

### Push what was shown

- `seogo sync` says under `push_plan` what a push would send where, with a code. `seogo sync --push --plan <code>` pushes exactly
  that: for an agent that asks its user in a chat. `--push --yes` stays as it is.

### Files by path

- New tool `file_find`: file names by pattern, or every line with a text (exactly as written, or a regular
  expression). It counts all hits and names the files it did not look at.
- New tool `file_read`: files of the workspace, some lines, one section, or the headings, and up to 20 files in one call.
  Both are listed only when `[files] roots` in `seogo.toml` opens folders; by default none is open. See
  [config.md](docs/config.md#files).

### Pick from a list of files

- `resource_list` also reads lists that something else keeps, e.g. an index of photos (`[[resources.catalogs]]` in
  `seogo.toml`): `where` finds entries, `pick` takes some at random. Owners take turns, and the last 60 picks do
  not come again while others match (kept in memory, so a restart forgets them). See
  [config.md](docs/config.md#resources).

### Photos of people, kept by seogo

- The registry of files can be the list of photos; no script has to keep one. A kind in `[[resources.kinds]]` can have
  `fields` (e.g. the scene), and `where` and `pick` of `resource_list` work for registered files too, not only for catalogs.
- `single = true` for a kind of which a person has one, e.g. the portrait: a new one archives the one before in the same write.
  `resource_update` with `status = "active"` brings an archived file back.
- `resource_register` takes a folder or a pattern as `path`, and with `catalog` the files of a catalog: up to 500 files in one
  write. `resource_update` takes `ids` for the same change of many files.
- The message of `seogo commit` names the first five things a write changed and the number of the others. The audit log has them all.
- **`node_get` says how many files a node has** (`resources`: a number for each kind) and does not list their ids under
  `relations` any more: with 5,000 photos the answer had 200 KB. Change to make: where the ids are needed, call `resource_list`
  with `id`.
- `resource_list` looks on the disk only for the files it shows. With `pick` it draws from the files of those who are here now.
- Nothing changes without the new settings, except the answer of `node_get`. Older versions read the registry as before, but
  refuse a `seogo.toml` with the new settings; see [config.md](docs/config.md#resources).

### Fixed: entries and texts that could be lost

- `seogo migrate` and `seogo export` left out memories that a server had answered but not yet written to its sqlite file when it
  was ended, and said `"verified": true`. Now they are written first (`--dry-run` only counts them), and nothing is changed when
  they cannot be read. A sqlite target replaced with `--force` no longer gets such old entries back at the next start.
- The first write to the wiki replaced a page at `[wiki] index` that a person had written. Now seogo changes only an index that it
  made (it has the line `generated by seogo`) or an empty one; the answer (`notice`) and `seogo check` say when it leaves one alone.
  Change to make: when seogo should keep a list you wrote, move its text to another page and delete the file.

### A guide for the pictures of people

- `workspace_guide` (and `seogo guide`) has the topic `photos`: what is there and what is missing, then one question at a time: the
  portrait by its number, references when new pictures are to be made, all other photos after a preview, and once whether they
  should go into git. It reads from the folder where it stopped. When `seogo.toml` has no place for pictures, it says what to add. The
  first interview ends with an offer of it for those who have pictures.
- `use` of a kind (`portrait`, `reference`, `photo`) says what the guide uses it for when it has a name of its own.
- `seogo check` and `resource_register` name files of a kind with `local_only = false` that are registered where they are and not
  in git yet: `seogo commit` takes only files that seogo wrote, so a person adds them with `git add`.
- The rule that they suggest for files that stay out of git covers all folders with such files, and never the folder of a person or
  one that holds anything else; then it is a rule on the kind.
- Every topic of the guide says how a setup in a chat goes: `seogo setup`, then `seogo setup --apply --plan <code>`.
- `resource_register` says the `size` of many files, also in the preview.
- A folder that `seogo init` makes for `personas` has the kinds `portrait`, `reference` and `photo` instead of `avatar`. Folders that
  are there stay as they are.

### Photos in git or not

- `local_only` of a kind now has a meaning: `true` = its files stay out of git, `false` = they belong in it. When git does something
  else, `resource_register` (under `git`) and `seogo check` say which files and which rule is missing.
- **`seogo commit` leaves out files of a kind with `local_only = true` that git does not have yet**, also when no rule excludes
  them. The answer and `seogo summary` say why. Before, it committed them. Change to make: when they should be in git, set
  `local_only = false`.
- `seogo mirror`, and with it `seogo sync`, no longer reads every file on both sides each time: the same size and time, or a pair
  that was compared before, is enough. `seogo mirror --compare` reads all of them. A copy keeps the time of its file.
- One file that `seogo mirror` cannot read, or that changes while it is copied, no longer stops it: it is named in `left`, the
  answer has an `error` (exit code 1), and the next run tries it again. What a copy left behind that was cut off is not copied, and is
  deleted a day after this PC first saw it.
- **`seogo sync` ends with exit code 1 when its mirror is not complete**, although `ok` stays `true` for the commits and the push:
  look at `mirror.error` or `warnings`. `runs.jsonl`, `seogo summary` and `seogo doctor` say it too. Before, only the answer did.

### Lists in the fields of a node

- `node_create`, `node_update` and `node_restore` take a list for a field with `list = true` in
  `[types.sources.write.fields]`, e.g. the rooms of a person. Before, they took only single values, so somebody in two rooms
  had to be written by hand. The answer says what a write adds to the list and takes from it. See [config.md](docs/config.md#typessources).

### A shorter tool list

- `node_query` and `resource_get` are not listed any more; `node_get` does both (`type` with `filter`; a resource by its
  id, now with `absolute_path` and `hash_ok`; its fields are under `fields`, and `exists` is `present`). They still
  answer when called, with a `deprecated` note, until 0.5.0 at least. Change to make: use `node_get`. Without `limit` it
  gives 50 nodes, `node_query` gives 100; `next` says where to go on.
- The description of `request_id`, repeated in every write tool, is shorter. The list is smaller than before
  the file tools were added.
- The `AGENTS.md` template says when to use the seogo tools and when your own file tools.

### Setting up in a conversation

- New tool `workspace_guide` and command `seogo guide`: the steps an agent follows to set the workspace up together with the
  user, one question at a time. Without a topic they say what is there and what comes next; the topics are `about`,
  `daily`, `where`, `check`, `connect`, `person`, `room`, `members`, `rules`, `memory`, `personal`, `keeper`, `care`, `nightly`
  and `other-pc`. They change nothing themselves. In English or Korean (`lang`, `--lang`, `SEOGO_LANG`).

### A world that everybody shares

- [config.md](docs/config.md#a-world) shows how the people of a workspace share a background: a company, a school or a village you
  made up, and who the user is there. Its facts are memories, and a rule says when to read and write them, so an agent that makes
  up where somebody lives looks first. No new setting and no new tool; `examples/team` has one.

### Agents answer as the people of the workspace

- In a workspace with people, the server instructions now start with a rule: answer every message as a person of the room, and
  prepare the room with `context_bundle` first. Before, an agent whose first message was a question or a check often did only
  that. `workspace_ping`, `workspace_check` and `workspace_types` say the same under `prepare`. No setting is needed:
  people are the bundle members that own memories. **It is on after the upgrade**; `enabled = false` in `[persona]` turns it
  off, and `seogo doctor` names the types it took for people. The table can also name other types or replace the rule. See
  [config.md](docs/config.md#persona).
- `seogo doctor` asks for `[persona]` when bundles have members and it cannot tell whether they are people. `seogo check` and
  `seogo doctor` warn when the server instructions are longer than some clients show.
- **seogo 0.3.1 and earlier refuse a config with `[persona]`.** Add it only when every PC that uses the workspace is upgraded.
  `seogo init` writes it for a workspace of personas.

### A room is prepared with a card and the basics of its people

- **The text of a bundle changes in a workspace with people.** It no longer has the texts of all members. It starts with a card
  (who speaks, what to call next, how to write the name labels), then the room's document, the rules, and one line about each person
  (label, id, `role`, `language`, `voice`). The texts of a person come with `ids`, before the agent writes as that person. A room
  with more than 12 people shows only those who lead it (`lead_where`). Before, a large room took several parts, and its own
  document could be missing from the first.
- `people = "full"` in the case of a bundle sends everybody's texts as before, with the card. `layout = "plain"` keeps the text of a
  bundle as it was, byte for byte. Workspaces without people are not affected.
- `<!-- seogo:omit begin -->` and `<!-- seogo:omit end -->` leave a stretch of the room's document out of the answer, e.g. a list of
  everybody. A file of `pick_docs` over 8,000 bytes is left out too. The card names both and says how to read them.
- See [config.md](docs/config.md#the-card-of-a-room). **seogo 0.3.1 and earlier refuse a config with the new settings** (`layout`,
  `people`, `max_basics`, `lead_where`). Add them only when every PC is upgraded. The markers are comments, which every version reads.

### A keeper of the workspace

- `[persona] keeper` names the person who answers questions about the workspace and changes it for the user. The card of the
  rooms with `keeper = true` in their case says who it is. `seogo doctor` says when the person is missing, resting or gone;
  the one who leads the room does it until then. See [config.md](docs/config.md#the-keeper).
- New tool `workspace_keeper` hands the job over. It is the only tool that writes `seogo.toml`, and only this value. It needs a
  role with the new group `workspace`; without one it is not listed. The keeper cannot be ended before somebody took over.

### A room says who leads it and which rules it follows

- `lead_from` and `rules_from` in `[[bundles.cases]]` name a field of the room, so that each room has its own values without a
  case of its own. `seogo check` warns about names that are not there. See
  [config.md](docs/config.md#what-a-room-says-itself).
- A closed room is not in the `rooms` of `workspace_types` any more, and `seogo check` does not render the bundles of what was
  ended.

### seogo finds who speaks

- `context_bundle` takes the message as `for`: the person it calls speaks, and their texts come with the room in one call. When it
  calls nobody, `pick_random` of the case picks somebody, else those of `lead_where` speak. A name that may be an ordinary word is
  only suggested in the card. `pick=N` takes N members at random.
- `have=["room:<code>"]` and `have=["<person>"]` leave out what the conversation has already. The code is on the card; when the
  room has changed since, it comes again.
- The card says how to look up more about a speaker. `recent_memories` can be set for a case, with tags of memories that
  are always shown (`memories_always`) or only counted (`memories_on_demand`).
- `warn_member_bytes`: `seogo check` and `seogo doctor` name the people whose texts are longer. The advice is one short file with what
  speaking needs, and another file for the rest; `seogo init` and the example are written like that.
- `seogo bundle` has `--for`, `--pick` and `--have`.
- See [config.md](docs/config.md#who-speaks). **seogo 0.3.1 and earlier refuse a config with the new settings** (`pick_random`,
  `recent_memories`, `memories_always`, `memories_on_demand`, `warn_member_bytes`). Add them only when every PC is upgraded.

### A rule that no room gets is named

- `seogo check`, `workspace_check` and `seogo doctor` warn about a section with an anchor (`{#id}`) of a type of rules when no
  bundle has it. Before, a new rule that nobody added to a bundle never reached a room prepared with seogo, and nothing
  said so. `not_in_bundles` of the `sections` source names the ones left out on purpose. See
  [config.md](docs/config.md#typessources).

### A wiki on two PCs

- Two PCs that both write wiki pages can share them with `seogo sync` without a conflict in the wiki log and index:
  git keeps the lines of both, and sync then puts right what a merge by lines gets wrong, in a commit of its own
  (`wiki_commit`). The first sync adds a second block to `.gitattributes` for this. A rule you have there for one of the two
  files stays, and seogo adds none for it. Update seogo on all PCs: 0.3.1 and older leave the block alone and merge by it
  too, but do not put the files right, so a page that was moved or archived can stay in the index until the next wiki write,
  and a log line can be there twice. Two equal log lines of two PCs become one.

### The wiki log says when and who

- A new line in the wiki log has the time and the name of who wrote: `- 2026-01-02 08:19 update [Title](path) (who)`. The time
  follows `settings.utc_offset_hours`. That is 0 (UTC) unless you set it: in Korea set 9. Without a name there are no
  parentheses, and a name longer than 60 characters is cut. A line of a move has the name in the same place and no longer the
  room; the audit log has it, and whole names. Lines that are there stay as they are. After a `seogo sync` the lines need not be
  in order of time. The log is for people and its form can change; programs read the audit log.
- `wiki_lint` does not take lines of the log for claims.

### A summary for people

- New command `seogo summary`: what each room wrote in the last 24 hours (`--days`, `--date`), new and changed pages, memory
  entries, commits, files left out and why, failed and slow writes, and whether everything is pushed. It begins with what someone
  should look at, in English or Korean (`--lang ko`), or as JSON. See
  [scheduling.md](docs/clients/scheduling.md#what-a-person-reads-the-next-day-seogo-summary).

### A failed nightly commit stays noted

- `seogo commit` and `seogo sync` note on this PC when each run began and how it ended (`.seogo/local/runs.jsonl`): the
  error, the commits, the files left out and whether it pushed. Before, the next commit that worked removed the only note of a
  failure. See [server-outage.md](docs/server-outage.md#the-runs-of-commit-and-sync).

### From `seogo init` to a running server

- `seogo init` also writes `.seogo/setup.toml` (port, start at login, the rooms that write, `[agents]`), so that
  `seogo setup --apply` works right after it. Before, it ended with "no .seogo/setup.toml". One that is there is kept.
- `seogo setup --apply` starts the server when `autostart` is on and none runs (Windows). Before, it came only with the next
  login, and an agent connected until then found no server. A port that another program has is named.
- `seogo setup` gives its plan a code, and `seogo setup --apply --plan <code>` carries out exactly that plan. An agent can so
  show the plan in a chat and run what the person agreed to; `--yes` runs whatever the plan is by then. The plan also shows the
  change of every `AGENTS.md` section it would replace, and the file the room tokens go to.

### `seogo sync --push` does not stop for a page that is made again

- When a page was moved and another one was made with its old name just before the push, the push stopped with
  `deleted_but_there` advice that did not fit. seogo now looks for such files only while nobody else can write.
- When a sync that was ended leaves files that only `git reset --hard` puts back, its message says to stop the server first.

### A killed server with a sqlite memory store loses no change

- A change that was answered while the memory was being written to the database file could be lost when the server was
  killed right then. It stays in the pending file now. The file's format is the same.

### Less memory for files

- The texts of wiki pages are no longer all in memory: links, titles and hashes are, and a text is read from its file
  when it is asked for and dropped after 10 minutes without use. Writes that are answered but not saved stay.
- The text of any other file is in memory once instead of twice. The copy in lower case, which only `node_search`
  needs, is made by the first search and dropped after 10 minutes too.
- The first search after such a pause reads the pages, so it takes longer than the next ones.
- A reload no longer looks through unchanged wiki pages for links and front matter again.

### Nothing is left behind by a kill

- Fixed: when seogo was killed while it wrote a new file next to an old one, the unfinished `.seogo-tmp-...` file stayed in the
  workspace for good. The next write or server start now removes it.

### Other

- Changes made outside seogo are loaded faster: a server looks only at the paths the file watcher
  reported, and at each file once. Everything is still checked every `full_check_minutes`, also
  when changes keep coming, and after a lost event or a watch error. The call log has `checked`
  and `paths_looked_at` for every apply. Details: [config.md](docs/config.md#background-work-and-the-file-watcher).
- The new step `disk.sync` in the call log is the time a write spent flushing files to disk, so a write that was slow
  only because the disk was busy can be told apart.

### Fixed

- `seogo commit`, also the nightly one, reads the files it commits and no longer every file of the repository. In a
  repository with many or large files on a busy hard disk that took longer than the 300 seconds a git command may run,
  so nothing was committed.
- `seogo setup --apply` showed the output of a client or schedule command that failed as it was. A command that printed its
  arguments showed the server token in `{url}`. The server token and the room tokens are masked now.
- A running server did not notice that `[commit.schedule]` was turned on: nothing was committed until its next start, while
  `seogo doctor` said that it commits daily. It now notices within a minute.
- The text of a `pick` bundle said to call again with `people=[...]`, which the `context_bundle` tool refuses. It now names
  `ids=[...]`, and `--people` for the command line.
- `seogo setup --apply` changed line ends outside its own sections of `AGENTS.md` when the file had both CRLF and LF. Now only
  the sections it adds or replaces change. A section copied from the web page (without `sha`) and then edited got a `sha`
  when another section was updated, so a later version would have replaced the edited text. It now stays an edited section. Files
  that already have such a `sha` are safe too: seogo replaces a section only when its text is one that an earlier seogo
  shipped. A section from a newer seogo is left alone.
- On Linux, a lock seogo let go could live on for a moment when seogo started a program (git, a hook) at the same time: the
  next write waited for nobody, and `seogo migrate` could say that a store is in use when no server ran. Locks now end when
  they are let go.
- With `core.autocrlf=true` (Windows), a log that git had written with CRLF, e.g. in the rebase of a `seogo sync`, was committed
  once more and then left out every time (`had uncommitted changes before seogo wrote it`): seogo added its lines with LF. It
  now adds them with the line end of the file, and commits a log that has both. There is nothing to do.
- With `core.autocrlf=true` (Windows), a wiki index that git had written with CRLF was written with LF by the next change of
  any page, also when it still said the same. git then named it as changed but had nothing to commit, and `seogo sync`
  stopped: "uncommitted changes that seogo did not write". The index, wiki pages and documents now keep the line ends they
  have, and are not written when nothing else differs. A file that an older version left like this no longer stops a sync.
- On Windows, a git that seogo had only half started when seogo itself was ended stayed for ever, and a program that reads the
  output of seogo to its end waited for ever. Now such a git ends with seogo. One that is at work still finishes what it does.
- A git hook that leaves a process running, with its output open, no longer holds `seogo commit` (and the write lock) until
  that process ends. seogo goes on 5 seconds after the last output.
- `seogo sync` says what to do when git was ended in the middle of a rebase and left its lock: `--abort` and `--continue`,
  which it named, both fail then.
- On Linux and macOS, a rebase finishes when `seogo sync` itself is ended, as on Windows.
- A request that was sent again with its `request_id` and could not start within 5 seconds was told that it "will not be written later", also when
  nobody had looked yet whether the first try counts. Now it says so only when that is known.
- A write or read that came while `seogo sync` put files away for a moment could fail with "cannot find the file" of a page it had nothing to
  do with. The folders are read once more then.

## 0.3.1 (2026-12-24)

Corrects the commit of a workspace on a slow disk. **Install it soon if a workspace is committed on Windows**: a `git
commit` that takes longer than two minutes with 0.3.0 or earlier can end in a commit without any file.

### Upgrading from 0.3.0

- Install it, then restart each server when no write is running
  ([release-checklist.md](docs/release-checklist.md#2-replace-the-version-on-a-pc)). `seogo commit` and `seogo sync` on the
  command line are corrected by the install alone; a server with `[commit.schedule]` only after its restart. Until the
  restart, 0.3.0 servers and the new command work together.
- **If a workspace is committed on Windows, look once whether it has such a commit**, before the next push. Nobody may have
  seen the error of a nightly commit. Not pushed yet: `git log --diff-filter=D --shortstat '@{u}..'` (with the quotes). Pushed
  already: `git log --diff-filter=D --shortstat`. It is a commit of seogo that deletes nearly every file.
- **Such a commit takes the files away on every other PC that pulls it.** On the PC that made it they are still there. Put it
  right on that PC: look at `git status` (the next step also takes in changes that are not committed yet), then `git add -A`,
  `git commit`, `git push`. The other PCs get the files back with their next pull. `git revert` does not work there, and
  `git reset --hard` can cost changes that are in no commit.
- No setting, file format, tool or argument changes; `min_seogo` stays.
- Going back to 0.3.0: [compatibility.md](docs/compatibility.md#going-back-from-031-to-030).
- From 0.2.1 or earlier: do what "Upgrading" says for 0.3.0 below, with 0.3.1.

### Fixed

- **A `git commit` that ran into seogo's time limit could go on and commit that every file is gone** (Windows). Git for
  Windows starts the real git from a small `git.exe`, and seogo ended only the small one and then removed the index the
  other still used. Now all processes are ended together, on every system, and a commit whose git was stopped is
  still looked at by the next `seogo commit` or `seogo sync`. The files in the workspace on that PC were not touched. How to
  find such a commit and put it right: "Upgrading" above.
- **A lock file left by such a git no longer stops every later commit** (`Unable to create ... commit-index.lock: File
  exists`). seogo uses a new index name for each commit and removes what was left after a day.
- **`seogo sync` does not push a commit of seogo that deletes files which are still in the folder** (`deleted_but_there`), also when
  there is no note about that commit. It says which files, and what to do. Files a person took out of git in a commit of
  their own, and files git ignores, do not count.
- A git command may take 5 minutes, not 2: on a busy hard disk the nightly commit ran into the limit. A rebase, and going
  back after one, may take 30: ended in the middle, they leave some files new and some old. If that happens all the
  same, the message no longer says that nothing was changed, but what to do.
- seogo's `git status` no longer locks `.git/index` for a moment, so it is not in the way of a person's git and leaves
  no lock when it is ended.

### Added

- `seogo doctor` says when the last commit failed, and why (`commit failed`), and names lock files that were left
  (`git locks`). It never removes a lock of git itself.

## 0.3.0 (2026-12-23)

One writer at a time, writes that wait for less, and a nightly push that does not get stuck. The file formats of a
workspace do not change.

### Upgrading from 0.2.1

- **Replace the command, the HTTP servers and the stdio servers together.** Install the new version and restart each
  server right after it, one at a time. Until its server is restarted, `seogo call` writes end with `server_refused`,
  `seogo memory add` queues the entry, and nothing is written. An old stdio server keeps writing by itself, without the
  new rules: restart the agent sessions that started one. Step by step:
  [release-checklist.md](docs/release-checklist.md#2-replace-the-version-on-a-pc).
- Rooms reconnect once after the restart. New arguments and tools are seen only then.
- With sqlite memory, decide **before the first `seogo commit` or `seogo sync`** whether memory may go into git
  (see "Cannot be undone").
- If a script or a bot runs `seogo sync`, let it report `dirty` (see "Breaking").
- `seogo check` and `workspace_check` have new warnings: a source or a wiki that gave nothing, and a wiki folder in the
  settings that does not exist. They do not change `ok` or the exit code; correct the setting, or create the folder.
- New settings are optional. Add them to a shared workspace only when every PC has 0.3.0, and raise `min_seogo` to
  `0.3.0` in the same commit: `warn_bytes`, `rules_on_demand` and `docs_on_demand` in `[[bundles]]` and
  `[[bundles.cases]]`. `[requests]` is a setting of one PC. Without them there is nothing to change.
- Going back to 0.2.1 has an order, and two things to look at first:
  [compatibility.md](docs/compatibility.md#going-back-from-030-to-021).

### Breaking

- `seogo sync` ends with exit code 0 and `ok: true` when the only problem is that files have uncommitted changes seogo
  did not write; before, it ended with 1 and pushed nothing. Change to make: read `dirty` to find such files.
- `seogo commit` ends with exit code 1 when a git hook added other files to seogo's commit; before, it ended with 0.
  Change to make: read the files the answer names, and take them out of the commit or push it yourself.
- `seogo sync` ends with exit code 1 in three cases where it could end with 0 before: a commit of seogo holds files a
  git hook added (it is not pushed); a merge, cherry-pick, revert or rebase is in progress (`in_progress`; `seogo commit`
  ends with 1 too); seogo's own changes could not be committed. Change to make: read the error, and finish what git
  has in progress.
- A write that cannot get the writer lock ends with the code `not_accepted` after 5 seconds; before, with `busy` after
  up to 30 seconds. Nothing was written in either case. Change to make: treat `not_accepted` like `busy` and send
  the request again. `busy` still exists: another program has the file open.
- `seogo call` and `seogo memory add` write through the running HTTP server. With a server of 0.2.1 or earlier a
  `seogo call` write ends with `server_refused`. Change to make: restart the server with this version.
- A write the workspace check refuses says `verification failed, nothing written` instead of `rolled back` and leaves
  no audit entry. The code stays `check_failed`.

### Cannot be undone

- **sqlite memory only:** the first `seogo commit` or `seogo sync`, also a scheduled one, puts every memory entry,
  archived ones too, into git as readable text. Once pushed, it stays in the history of every clone. To keep memory out of git, ignore
  the folder (`/memory-export/`) in `.gitignore` before that.

### The first steps say what is missing

- `seogo check` (also `workspace_check`) warns when a source of a type, or the wiki, gave nothing, and says where it
  looked. Before, `seogo init` in a folder whose files are not under `notes/` ended with `"ok": true, "nodes": 0`. It is
  a warning: `ok` and the exit code stay as they were. A folder or file that is there and empty is not
  reported, unless nothing at all was read.
- Without a `seogo.toml` the error says to run `seogo init`, or names the folder above or below that has one.
- The README starts with a copy of `examples/team`, so that search and a context bundle work before any
  configuration. It no longer says that memory is consolidated periodically; seogo never did that.
- The README and `install.sh` say that the macOS files are built but not tested.

### A file that is open in another program no longer stops every write

- On Windows, a file that another program had open for a moment while seogo replaced it left a failed rollback,
  and from then on every write and `seogo commit` was refused until a person deleted a folder (also in 0.2.1).
  Now a write waits up to 2 seconds for the file. If it stays open, only this write fails (`busy`, naming the
  file) and nothing was written. Writes to other files go on meanwhile.
- A rollback that did not finish is tried again by the next write or server start, also one that an
  earlier version left. While a file is still open elsewhere, only writes to that file and `seogo commit` wait.
  A person is needed only when somebody edited a file after the failed write had replaced it, or when seogo may
  not replace the file; the error names the file and its backup, and `seogo check` and `seogo doctor` say the same.
- A file that somebody saves while seogo is about to replace it is compared once more right before it is
  replaced. The write then ends with `conflict` and is taken back completely; before, their text was lost. On
  Windows other programs cannot write into the file between this comparison and the replacement: they are told that
  the file is in use (for about a millisecond). An editor that saves
  by putting a new file in place of the old one can still slip in there. What gap is left is in [write-guarantees.md](docs/write-guarantees.md#what-is-not-guaranteed).

### `seogo call` without a server always leaves its line in the call log

- The line is written after the answer, and a process that ended right then could lose it. The process now waits for
  its last lines (2 seconds at most). A running server answers as fast as before.

### An edit at the moment of a write is not lost

- A write read some files twice while it was prepared. What somebody saved between the two was overwritten, and the
  write answered as done (also in 0.2.1). It happened to a wiki log that did not exist yet or is not one of the wiki's
  `pages`, and to a page changed by `wiki_page_update` without `expect_sha`. Now each file is read once: the page
  update ends with `conflict`, and a log line is added to what the file says now.
- Memory in Markdown files: an entry edited by hand without a new `updated` time while seogo changed it was overwritten.
  Now the whole entry is compared, and the change ends with `conflict`. `seogo memory upgrade` no longer removes an old
  file that was edited while it was converted.

### The nightly commit and push no longer gets stuck

- `seogo sync` goes on when files have uncommitted changes that seogo did not
  write, as long as the remote has no new commits: what is committed is pushed,
  and the files are listed under `dirty` and in `warnings`. Before, one
  unfinished edit stopped every push. With new commits on the remote it stops as
  before. seogo never commits, stashes or changes such files, and never forces a push.
- **Exit code:** in that case `seogo sync` now ends with 0 and `ok: true` instead
  of 1 and `ok: false`. A script that used the exit code to find
  uncommitted files should look at `dirty`.
- When anything is uncommitted, new files too, the committed files are checked alone
  (`commit_check`). An unfinished edit or new file does not stop the push, and a
  commit that passes only together with uncommitted changes is not pushed.
- **Not pushed any more:** a commit of seogo to which a git hook added other files.
  `seogo commit` and `seogo sync` then end with exit code 1 (`seogo commit` ended with 0) and name the files; the
  commit is left as it is and held back until a person takes the files out or pushes it.
- `seogo commit` and `seogo sync` leave a merge, cherry-pick, revert or rebase in
  progress alone (`in_progress`, exit code 1). Before, the commit of the seogo blocks could end a merge without
  the changes of the other PC.
- `seogo sync` ends with exit code 1 whenever seogo's own changes cannot be committed; before, it
  could go on and end with 0.
- `sync --push` pushes exactly the commit it checked, not what was committed meanwhile.
- Fixed: a write of another process between the commit and the rebase of `seogo
  sync` made it fail with a wrong reason ("conflict with local commits"). It is
  now committed first (`committed_again`); other reasons why git does not rebase
  are named.
- Fixed: when seogo was stopped right after its commit, `git status` went on showing the files as
  changed, and with sqlite memory every later `seogo commit` failed on an empty commit. The
  next run now brings git's index up to date and leaves alone what a person staged.
- Fixed: a page with a person's uncommitted edit stayed out of every later `seogo commit`, also after the
  person had committed it, when seogo wrote to it again before the next `seogo commit`. Now only edits that
  are still uncommitted keep a page out; they are never part of seogo's commit, as before.
- Fixed: files that a git hook added to seogo's commit were left behind in git's index. A new file showed as a
  staged deletion, and the next `git commit` of a person would have deleted it. The index now follows the commit for
  these files too, except for what a person staged, also when that is a folder where the commit has a file or
  the other way round.
- In the reflog seogo's commits are named `seogo-<id>: ...` instead of `commit: ...`.
- The person's git settings (`log.showSignature`, output encoding, quoted file names) no longer change
  what seogo reads from git. With signed commits, `log.showSignature` and `color.ui = always`
  a commit a hook added files to could be pushed.
- A push that fails is now part of the report (`push.error`, `ok: false`) instead of
  only a line on standard error. The exit code stays 1.
- `seogo doctor` shows changes that are not committed (`uncommitted`) and commits
  that are not pushed (`unpushed`), with the age of the oldest, and warns from 2 days
  on. It compares with the last fetch and does not use the network.
- Fixed: a server that read the workspace during the rebase of a `seogo sync` could
  leave pages out of the index at its next page write.
- `seogo check` warns about folders in the wiki settings that do not exist.
- Writes rebuild the workspace in memory faster: each pattern is compiled once, not again for every write.
- Fixed: a memory added while `seogo migrate` replaced the store of a workspace
  could be lost. `migrate` and `export` into a workspace now hold the writer lock.
- Fixed: when the first file in a list from git had a name that starts with a space, seogo read the
  name without the space.
- Fixed: after a cut last line in the audit log the next entry was unreadable
  too, and after a cut inside a letter `seogo commit` found nothing to commit.
- Fixed: a server did not notice an audit log that was replaced by one of the
  same length or longer, so the page index could miss a page until the next page write.
- Fixed: after other processes wrote very much, every page write of a server could end with
  `not_accepted`. The next try now goes on where the last one stopped.
- Details: [scheduling.md](docs/clients/scheduling.md#nightly-backup-commit-and-push),
  [DESIGN.md](docs/DESIGN.md#211-git).

### See how large a bundle is, and keep it small

- `seogo bundle <name> [target] --size` prints the size of one target's text, or
  of every target's, in bytes and characters, split into rules, the target's
  doc, member docs, memories and the rest. `context_bundle` has `mode="size"`.
- New setting `warn_bytes` in `[[bundles]]` and `[[bundles.cases]]`: `seogo
  check`, `workspace_check` and `seogo doctor` warn about texts that are larger.
- New settings `rules_on_demand` and `docs_on_demand` in `[[bundles.cases]]`: the
  text only names these rules and member docs, with one line each and the call
  that reads them. `include` loads such a doc in full.
- Without these settings bundle texts and warnings do not change. Earlier
  versions refuse the settings, so upgrade every PC first. Details:
  [config.md](docs/config.md#bundle-sizes).

### sqlite memory travels through git by itself

- `seogo commit` and `seogo sync` export a sqlite memory store as entry files
  next to the database (`memory.db` -> `memory-export/<owner>/<id>.md`) and
  commit them; nobody runs `seogo export` for that any more. Writes that a
  running or killed server or the `memory add` queue still holds are included.
- The first use after `git clone` builds the database from those files, and
  files changed by `git pull` are taken in, also by a running server.
- An entry changed on this PC and in git keeps the later version; the other
  one is kept as an archived entry. `seogo doctor` (new item `memory
  export`), `seogo check`, commit answers and memory write answers name it.
- The managed `.gitignore` block lists the database files, also without
  `.seogo/setup.toml`; `seogo sync` writes it.
- **Existing sqlite workspaces:** the first `seogo commit` (or `seogo sync`, or
  the daily schedule) puts every memory entry, archived ones too, into git as
  readable text, also when `[commit] paths` does not list the export folder
  (commit and sync answers and `seogo doctor` say so). To keep memory out of git,
  ignore the folder (`/memory-export/`) in `.gitignore` before that; `seogo
  doctor` then warns that it is not committed. Update every PC
  that syncs the workspace: earlier versions neither read the folder nor keep
  the new `.gitignore` lines. Markdown workspaces do not change. Details:
  [DESIGN.md 2.9](docs/DESIGN.md#sqlite-and-git-the-export-folder).
- A commit of thousands of files no longer exceeds the Windows command line
  limit.
- `scripts/test-linux.ps1 -Volume <name>` uses another build volume.
- `scripts/bench_writes.py` times a fixed mix of writes on a copy of a workspace, and
  `scripts/call_stats.py` makes the same tables from the call log (see CONTRIBUTING.md).

### The command line writes through the running server

- `seogo call` and `seogo memory add` hand their work to the HTTP server that
  runs for the workspace, instead of loading every file themselves. Answers and
  exit codes stay the same. Without a server they work as before; `--direct`
  never asks the server.
- When the server gives no answer, the command does not write by itself: it
  ends with the error `no_answer`, says that it is not known whether the change
  was written, and names the request number to try again with. `memory add`
  queues the entry instead, as it does when a lock is held; it also queues it when
  the server refuses it or the state folder cannot be written. Reads fall back to
  the files. `seogo call --wait` sets how long to wait (default 60 seconds).
- **Restart the servers with this version when you upgrade.** With a server of
  0.2.1 or earlier, `seogo call` writes end with an error, `memory add` queues
  the entry, and nothing is written until the restart (`--direct` still writes).
- A command sends the server token only to a server that has proved to know it:
  `seogo call`, `memory add`, `status`, `bundle` and `doctor`. With a server of
  0.2.1 or earlier `status` says that it is not running and `bundle` reads the files.
- `seogo call` and `memory add` never write by a server that uses another config
  file (`--config`).
- Through a server, writes from the command line run the per-PC hook
  `on_change`. Before, they never did.
- New argument `request_id` on every write tool, made up by the command line
  when not given (`--request-id`). The same number and request is written once,
  also after a restart; later tries get the first answer. The same number with
  another request is the error `request_id_reused`. Numbers are kept for 7 days
  in the per-PC state folder (`[requests] keep_days` in the local config).
  Answers and audit entries show the number.
- The call log names the seogo version (`seogo`), says whether a write changed
  anything (`wrote`) and marks calls of the command line (`client`).
  `scripts/call_stats.py` uses them and still reads older logs.
- Details: [write-guarantees.md](docs/write-guarantees.md#one-write-per-request-number),
  [server-outage.md](docs/server-outage.md), [compatibility.md](docs/compatibility.md#mixed-versions).

### One writer per workspace

- A stdio server hands its tool calls to the HTTP server while one runs, with
  the same rules as `seogo call`: a write that gets no answer is not done
  a second time, and the error names the `request_id` to try again with. It looks
  for the HTTP server at every call. `seogo serve --direct` never does.
- Every write takes the workspace's writer lock `.seogo/local/write.lock`, now
  also memory writes, the queue, `seogo import` and the git files step of
  `seogo setup --apply`. **New:** a memory write waits while a commit or sync runs;
  after 5 seconds it ends with `not_accepted` (`seogo memory add`
  waits `--lock-wait` seconds and queues the entry).
- Fixed: when two processes created wiki pages at the same time, the page index
  could lose the page of one of them until a later page write. A write
  now takes in what other processes wrote before it had the lock.
- The error of a wait in vain says that nothing was written and which process
  has the lock. When that process is killed the next one goes on by itself.
- Details: [write-guarantees.md](docs/write-guarantees.md#one-writer-at-a-time),
  [server-outage.md](docs/server-outage.md#stdio-servers).

### Writes no longer wait for a reload

- A write tool reads only the files it changes. Before, every write waited for
  a check of the whole workspace and for any reload that was running, which on
  a busy disk could take minutes. A target edited by hand a moment ago is still
  never overwritten with old content.
- The workspace check of a write now runs in memory, before anything is
  written, and refuses the same mistakes as before (`check_failed`). The message
  says `verification failed, nothing written` instead of `rolled back`, and a
  refused write leaves no audit entry.
- New error code `not_accepted`: a write that cannot start within 5 seconds
  (a held lock, slow files) ends with it. Nothing was written and the request
  is never written later, so it is safe to send it again. Before, a write
  waited up to 30 seconds for the lock and ended with `busy`.
- After a write the server reads the files again in the background. The next
  read sees the write at once, as before.
- A write no longer loads outside changes of files it does not touch. They are
  applied when the server is idle, as for reads, and answers say so
  (`snapshot_stale`); `workspace_check` still loads them at once.
- File formats and the fields of successful answers do not change. Details:
  [write-guarantees.md](docs/write-guarantees.md).

### Dry runs count the lines that really change

- `added_lines` and `removed_lines` of a dry run were wrong for every write
  tool in two cases. A file that changes in two places (the wiki index when a
  page moves) counted all lines between them, and a diff longer than 20000
  bytes was counted only up to where it is cut, so a move could show the index
  as "added 0, removed 148". Both numbers are now those of the whole change.
- The diff of a dry run, of `seogo approve` and of `seogo setup` (`[agents]`)
  shows one `@@ line N @@` part per place that changes, without the unchanged
  lines between them. Confirmation codes do not change.

### Settings of a newer version

- When seogo cannot read `seogo.toml`, `.seogo/setup.toml` or the local
  config, it checks `min_seogo` first. If this seogo is older, the error
  starts with the version the workspace needs and how to upgrade.
- Otherwise an unknown key is an error as before, and the message adds that
  it is a typo or a setting of a newer seogo (also for `.seogo/client.toml`).
- `seogo doctor` and `seogo setup` say how to upgrade when the version is
  below `min_seogo`.
- Versions up to 0.2.1 still answer only `unknown field`. Details:
  [compatibility.md](docs/compatibility.md#mixed-versions).

### Documentation

- The README, the design document, `seogo --help` and the package description
  define seogo in one new sentence: a shared library for a team of AI agents.
  Nothing changes in how seogo works.

## 0.2.1 (2026-12-22)

### Upgrading from 0.2.0

- Install over 0.2.0 while the servers run, then restart each server
  ([upgrade-0.2.md](docs/upgrade-0.2.md#from-020-to-021)). No data, URL,
  token or scheduled task changes. Restart when no write is running: a
  write that is still being checked when its server stops is rolled back.
- `[[wiki.areas]]` is optional. 0.2.0 refuses it, so add it to a shared
  workspace only once every PC that serves or checks it runs 0.2.1, and set
  `min_seogo = "0.2.1"` in `.seogo/setup.toml` in the same commit.

### Known limits

- After a timeout, adding a memory again with slightly different text can
  create a duplicate. The same text is recognised.
- `wiki_page_update` without `expect_sha` can overwrite a change someone
  else made since the page was read. Pass the `sha256` from `wiki_page_get`.
- The macOS files are built without running the tests on macOS.

### Added

- `[[wiki.areas]]`: per-folder wiki rules with `path`, `read_only`,
  `page_dir`, `lint_unsourced` and `stale_days`. A page follows the area
  with the longest path that contains it; keys an area leaves out come from
  `[wiki]`. A folder such as `decisions/` can be a read-only area instead of
  `[write] protected`, and `wiki/business/` can have its own lint settings.
  The single `[wiki]` keys work as before
  ([config.md](docs/config.md#wikiareas)).
- `wiki_page_create` takes `area`, `dir` (a subfolder under the page
  folder; `..`, absolute paths and globs are refused) and `frontmatter`
  (extra keys: strings, numbers, booleans or lists of those), so a page with
  its front matter is created in one call.
- `wiki_page_update` takes `expect_sha` (refuses a page that changed since
  it was read; the `conflict` error's hint names the current sha256) and
  `body_only` (keeps the front matter, replaces the body).
- `wiki_page_get` answers `sha256`, `area` and `read_only`.
- `wiki_page_move` moves a page to another folder (`dir` under the page
  folder, or `area`), keeping its file name unless `slug` is given. It
  takes `expect_sha`, refuses read-only areas at either end, rewrites the
  `[[...]]` and Markdown links that reach the page (and the moved page's
  own relative links), regenerates the index and logs
  `move [title](new) from <old path> (by <actor>, room <room>)`. Folder
  names may be non-ASCII. The audit entry names both paths, and
  `wiki_history` follows the page back through its moves (`paths`).
  `wiki_page_move` can be listed in `[permissions] confirm`.
  The AGENTS.md template's `tools` section (now v3) names it; `seogo
  doctor` reports an untouched v2 section as behind and `seogo setup
  --apply` updates it.

### Changed

- `wiki_page_update` sets front matter `updated` to today when the new text
  has front matter. Pass `refresh_updated: false` to keep the date you
  give. Pages without front matter get none added.
- `wiki_page_create` refuses a path that `[wiki] pages` does not match (the
  file would not have been a page).
- The wiki write tools are listed when `[wiki]` or any area is writable.
- Archiving a page replaces `status` where it stands in the front matter
  instead of moving it to the end.
- The call log no longer keeps error messages, which name nodes, people and
  files. An error is logged as its code, the length of its message
  (`chars`) and a 12-digit `hash` of it (`{"code", "chars", "hash"}`
  instead of `{"code", "message"}`).
- AGENTS.md template: the `outage` section (now v3) says
  `seogo bundle <bundle> --room <room> --direct` with the bundle the room
  prepares with. Without a name the command uses the default bundle
  (`room`), which in a workspace with a session bundle leaves out the
  room's rules. `seogo doctor` reports an untouched v2 section as behind;
  `seogo setup --apply` updates it.

### Fixed

- Reloads after an outside change could take minutes on Windows when the
  server was started by the Task Scheduler (`seogo setup`, `seogo service
  install`). Tasks run at low CPU, disk and memory priority by default, so
  the server hardly ran while other programs kept the PC busy. `seogo serve` and
  `seogow` (which the tasks start) now set themselves back to normal
  priority at start; the registered task needs no
  change. `SEOGO_PRIORITY=inherit` keeps the old behaviour. `/health` shows
  `priority` on Windows.
- A reload read every source file again even when one had changed. Unchanged
  files (same mtime and size) now come from memory. A write call checks its
  result with the same reload while it holds the write lock, so with the
  priority above a write could be on disk within a second and still time out
  at the client, and other writes failed with `busy`.
- A lookup of a file added moments ago answered a plain `not_found` while the
  change waited to be loaded. The server now applies the waiting changes
  first (at most 5 s) and looks again; if they still wait, the error says so
  (`snapshot_stale`, `pending_changes`, `snapshot_loaded_at` and a hint to
  retry).
- Repeating a call that timed out at the client is safer. `memory_add` looks
  for a duplicate and writes under one lock per owner, also across processes
  (the server and `seogo memory add`). `wiki_page_update` with the text the
  page already has answers `ok` with `unchanged: true`, writes no second log
  line and is no `expect_sha` conflict.
- `wiki_page_create` added `# <title>` above a body that already started
  with an H1, so the page had two. Now a body that starts with an H1
  (after blank lines) keeps it and no second one is added; when it differs
  from `title`, the answer says so (`h1`, `notice`). `wiki_page_update`
  with `body_only` keeps the page's current H1 when the new body has none.
- Two sections of one file with the same id (the same `{#anchor}`, or the
  same title without an anchor) were merged into one node, and reads showed
  only the first body. Now the first section keeps the id and every later
  one becomes its own node `<id>@<line>` (the line of its heading), so no
  text is lost. `workspace_check` lists each repeat with both places in
  `warnings` and `duplicate_ids`, `seogo doctor` shows a `duplicate ids`
  warning, and reading either node (`node_get`, `seogo get`) adds a
  `warning` with the same text. Give the later section its own anchor to
  clear it.
- `seogo doctor` counted the file watcher's background reloads
  (`"event": "apply"` lines in the call log) as slow calls, shown as
  `newest: ? took 91.0 s`. They are no longer calls. A slow reload is
  mentioned in the call log item; one of 30 s or more is a warning, because
  reads miss outside changes meanwhile. The `watch` item also warns when the
  last apply took that long, when a change has waited 60 s, and when the
  server runs at low priority.

## 0.2.0 (2026-12-22)

Lookups by id or name no longer depend on which type a short id or a name
happens to belong to. The rules are written down in
[DESIGN.md 2.4](docs/DESIGN.md#24-lookup-rules).

### Upgrading from 0.1.x

Step by step for a PC that runs HTTP servers at login:
[docs/upgrade-0.2.md](docs/upgrade-0.2.md).

- Install over 0.1.x with `install.ps1` / `install.sh` while the servers
  run, then restart each server (Windows: `Stop-ScheduledTask` and
  `Start-ScheduledTask` on its `seogo-<folder>-<hash>` task). A running
  server keeps the old binary until it restarts; rooms see a few seconds
  without an answer.
- Clients that read `candidates` from a successful `node_get` answer must
  read `error.candidates` from the `ambiguous` error instead (see
  Breaking).
- New settings are optional and their defaults need no change:
  - `[idle]` in the per-PC local config (`quiet_ms`, `max_delay_ms`,
    `full_check_minutes`, `watch`);
  - `memory.sqlite_sync` in `seogo.toml` (only for the sqlite backend);
  - `[agents]` in `.seogo/setup.toml`.
  0.1.x refuses unknown keys, so add `memory.sqlite_sync` or `[agents]` to
  a shared workspace only once every PC that serves or checks it runs
  0.2.0, and set `min_seogo = "0.2.0"` in `.seogo/setup.toml` then.
- Building from source needs Rust 1.100 or newer.
- New per-PC files, all outside the workspace: the call log
  (`%APPDATA%/seogo/logs`, `~/.local/state/seogo/logs`,
  `~/Library/Logs/seogo`). Inside the workspace only git-ignored folders
  are used (`.seogo/local/pending/`, the memory `.locks` folder).

### Breaking

- The minimum supported Rust version is 1.100 (was 1.89): seogo now uses the
  `notify` crate for file watching, which needs a newer Rust, and the MSRV
  follows the current stable release while seogo is in 0.x pre-release.
  Prebuilt binaries are not affected. `notify` is licensed CC0-1.0, now on
  the cargo-deny allow list.
- `node_get` with one `id` that matches several nodes answers with an error
  (`isError: true`, code `ambiguous`) instead of a successful
  `{"candidates": [...]}`. The candidates, in the same shape (`type`, `id`,
  `label`, `status`), are now in `error.candidates`, and `error.hint` says
  what to add. Change to make: on code `ambiguous`, read `error.candidates`
  and call again with `type` (or one candidate's `id`). `seogo get` prints
  the error and exits with 1. Calls that matched one node answer as before.

### Added

- Servers watch the source folders and apply outside changes in the
  background, when no call has run for 2 s or at the latest after 30 s.
  Reads answer from the loaded snapshot at once instead of checking about a
  thousand files and waiting for a reload; one slow reload on a busy disk no
  longer makes every call in every room time out. While changes wait, JSON
  answers carry `snapshot_stale`, `pending_changes` and `snapshot_loaded_at`,
  and text answers end with a `<!-- seogo: snapshot_stale ... -->` line.
  Writes, approval gates and `workspace_check` still see the files as they
  are, and seogo's own writes are visible to the next read. Overflows, watch
  errors and replaced folders lead to a full check; a full check also runs
  every 10 minutes while idle; where folders cannot be watched the server
  checks on every call as before. The timing is set per PC in the local
  config `[idle]` (`quiet_ms`, `max_delay_ms`, `full_check_minutes`,
  `watch`). See
  [config.md](docs/config.md#background-work-and-the-file-watcher).
- An idle scheduler shared by background jobs (`seogo::idle`): a job
  implements `IdleJob` and registers with `Workspace::scheduler`.
- `GET /health/<token>` has a `watch` object and `seogo doctor` a `watch`
  item: watching or checking every call (and why), changes waiting, the last
  apply, overflows and errors.
- A per-PC call log: every MCP tool call adds one JSON line (time, tool,
  duration, outcome, answer size, argument names with sizes, and the time
  spent in each step inside the server) to `%APPDATA%/seogo/logs` on Windows,
  `~/.local/state/seogo/logs` on Linux and `~/Library/Logs/seogo` on macOS
  (`SEOGO_LOG_DIR` moves it, `SEOGO_LOG=off` turns it off). It is rotated by
  day and size and kept to 14 days and 50 MB. Argument values, tokens,
  confirm codes and text bodies are never written. A call still running after
  10 s is logged while it runs. See
  [config.md](docs/config.md#call-log-per-pc).
- `seogo doctor` shows the call log folder and, for the last 24 hours, the
  failed calls and the calls that took 10 s or more or never finished.
- `memory.sqlite_sync` (`"idle"`, the default, or `"immediate"`) chooses
  when a server writes sqlite memory changes to the database file.
  Memory write answers, `workspace_check` and `/health` show `memory_sync`
  (changes waiting for the file, last write to the file, conflicts), and
  `seogo doctor` shows it per running server and reports changes left by a
  server that ended early. The call log has each sync (`"job": "memory_sync"`)
  and the steps `memory.pull` and `memory.pending_file`.

- Working through a slow or stuck server
  ([docs/server-outage.md](docs/server-outage.md)):
  - `workspace_ping`: a liveness check that loads nothing, for room start.
  - `seogo log-incident --tool <tool> --room <room> --kind timeout|error
    [--note ...]` records a call a client saw time out or fail, one line in
    the call log (`"event": "incident"`). It takes no tokens, confirm codes
    or texts.
  - `seogo memory add` queues an entry in `.seogo/local/pending/` when
    every check passed but the write could not be made (the owner's lock
    stayed busy past `--lock-wait`, default 30 s, or an I/O error), and
    exits with 2. `seogo memory pending [--apply]` and every server start
    write queued entries once each; failed ones stay with their error.
    `--no-queue` keeps the old behaviour.
  - `seogo commit` records the files it leaves out because someone changed
    them (`skipped` in `.seogo/local/commit-state.json`, with first and
    last time).
  - `seogo doctor` items `pending memory`, `commit skipped` and
    `incidents` (last 7 days).
- An AGENTS.md template ([templates/AGENTS.md](templates/AGENTS.md),
  [docs/agents-md.md](docs/agents-md.md)): the workspace-independent seogo
  rules (preparing a room, tools and write rights, approvals, server
  failures, memory) as marked sections. With `[agents]` in
  `.seogo/setup.toml`, `seogo setup` lists missing, outdated and edited
  sections, and `--apply` adds missing ones and replaces only the ones
  nobody edited (edited ones are shown as a diff). `seogo doctor` reports
  old or unknown tool names in `AGENTS.md` with their replacements,
  sections behind this seogo and unfilled values. A setup.toml with
  `[agents]` needs this seogo or newer.
- `node_related` takes an optional `related_type`: only nodes of that type
  are returned, while the walk still passes through nodes of other types
  (with `depth: 2` a person reaches the other members of their rooms). An
  unknown type is refused. Without it the answer is the same as before.
- `node_related` items carry `via_type` next to `via`, since ids are not
  unique across types.
- `node_get` and `node_related` describe `type` in their input schema as the
  way to pick between nodes that share an id or a name.

### Changed

- A server with the sqlite memory backend now loads the database into memory
  at start, reads, writes and searches (FTS5) there, and writes only the rows
  it changed back to the file as a job of the idle scheduler (once no call
  came for 2 s, or at the latest 30 s after the first unwritten change; this
  PC's `[idle]` settings), and at shutdown (stdin closed, Ctrl+C, SIGTERM,
  console close). Rows other writers (`seogo memory add`,
  other servers) changed are read first and kept; a row changed on both sides
  keeps the later `updated`. Every change is first written to a small pending
  file, so a killed server loses nothing: the next server start writes it.
  `memory.sqlite_sync = "immediate"` keeps the earlier behaviour (every read
  and write on the file). Command-line tools always use the file. See
  [DESIGN.md 2.9](docs/DESIGN.md#29-memory-store-and-backends).

### Fixed

- `workspace_check` over stdio no longer hangs on Windows when the workspace
  is a git repository. Its `git check-ignore` inherited the server's stdin,
  the MCP pipe, and could block on it until the client gave up ("The
  operation timed out."); later calls on the connection still answered. git
  now runs with no stdin, captured output and a 10 s limit, and a git error
  is a warning instead of a wrong answer. Hooks no longer inherit the
  server's stdout either (in a stdio server it is the MCP channel).
- An id that several types share (a room `08` and a team `08`) is ambiguous
  even when only one of them also has it as an alias; before, the alias step
  could pick one of them without saying so (for example a resource and a
  room with the same id gave the room).
- Ambiguity errors name each candidate by type and id and say how to pick
  one: "give type (team or room)" when the candidates differ in type, else
  "use the id of one". Before, a room and a team with the same name were
  listed as two identical labels, and the hint asked for the exact id, which
  both share. `node_get` (also with `ids`) and `node_related` add
  `candidates` and a matching `hint` to the error object; write tools give
  the same message.

## 0.1.1 (2026-12-19)

### Upgrading from 0.1.0 on Windows

A task registered by 0.1.0 starts `seogo.exe` directly, and 0.1.1 keeps a
task that already has the name, so after the upgrade it still opens a
console window. To switch it to `seogow.exe`, remove it and register it
again: run the lines `seogo service uninstall` prints, then `seogo setup
--apply` (or the lines `seogo service install` prints). The daily commit
task (`seogo-commit-<folder>`) is replaced the same way:
`Unregister-ScheduledTask -TaskName 'seogo-commit-<folder>'`, then `seogo
setup --apply`.

### Fixed

- Windows autostart works for a standard user. `seogo setup --apply` and
  `seogo service install` register the task through PowerShell
  `Register-ScheduledTask` with a logon trigger for the current user and the
  `Limited` run level instead of `schtasks /SC ONLOGON` (which a user
  without administrator rights cannot use: "Access is denied"). A task that
  already has the name is kept as it is. The server task has no time limit
  (`schtasks` stopped it after 72 hours). The daily commit task
  (`[schedule] runner = "os"`) is registered the same way.
- No console window at logon: the Windows tasks start the new
  `seogow.exe`, which runs `seogo.exe` without one (the release zip and
  `install.ps1` install both). seogo runs in a job object that ends with
  `seogow.exe`, so stopping the task (`Stop-ScheduledTask`) also stops the
  server.
- The task registration script never contains a name, path or time as
  text: each reaches PowerShell as base64 and is decoded there, so a folder
  or user name with `'`, a curly quote (which PowerShell also ends a string
  at) or `$()` can neither break the registration nor run a command. An
  existing task is looked up by its exact name (`[` `]` `*` `?` are not
  wildcards). A comment at the start of the script shows the values.
- Pending approvals, the setup state and the schedule state are never
  written to or read from a `.seogo`, `.seogo/local` or
  `.seogo/local/approvals` folder that is a link or junction (a dry run
  could write its preview outside the workspace).
- Recovery after a crash honours the workspace's own protected paths
  (`[write] protected` and the config file), not only the built-in ones: a
  journal that names one blocks writes and keeps its backup instead of
  being restored over the protected path.
- A journal folder without `journal.json` is removed only when its name is
  a transaction id and it holds nothing but plain journal save files;
  before, any folder whose entries started with the save prefix was removed
  recursively, sub-folders included.
- A hard-link count that cannot be read (Windows and Unix) counts as a
  second name: backups and journals are not read and the audit log is not
  appended to.
- `seogo commit` in a workspace that is a subfolder of the repository
  checks the whole repository for changes it did not make, compares files
  with HEAD at the right path (before, every file seogo changed there was
  skipped as "had uncommitted changes") and finds its temporary index
  (git read a relative `GIT_INDEX_FILE` from the repository top).
- `seogo commit` never undoes a commit that lands while it builds its own,
  and never takes one off the branch. The tree is built on the HEAD it
  started from; after `git commit`, seogo finds its own commit by that
  tree. A commit that landed just before it (so seogo's would undo it):
  if seogo's commit is still the branch tip, the branch is put back to the
  other commit (compare-and-swap) and nothing is committed; if more
  commits are already on top, the branch is left as it is and the error
  names seogo's commit to check (`git revert`). A commit that lands right
  after seogo's stays, and seogo's counts. The real index is checked and
  reset while seogo holds git's `index.lock`, so a `git add` in between
  fails on the lock instead of being overwritten.
- When the real index cannot be replaced after a commit (another program
  holds it open on Windows), seogo retries for about a second, then keeps
  the index as it was and reports the paths as `index_kept`; the commit
  counts instead of being reported as an error.
- `seogo commit` takes a deletion seogo made that a person already staged
  (`git add -A`) instead of holding it as "other content staged".
- Errors, `seogo check` and `seogo doctor` say which writes a leftover
  journal blocks (transaction writes and `seogo commit`; memory entries use
  their own lock and are not blocked), and tell a finished write's leftover
  folder and an interrupted write that the next write rolls back (nothing
  to do) from one that needs a person. A journal folder that holds only
  journal save files counts as a finished write's folder (recovery removes
  it), and such folders no longer stop `seogo commit` or `seogo commit
  --dry-run`.
- `install.ps1`: a second upgrade while the server still runs the copy
  set aside by the first no longer fails; the running copy is moved aside
  under its own name and removed by a later install.
- `scripts/package.sh` without 7-Zip (Git Bash on Windows): passes a
  Windows path to `Compress-Archive` and fails when no archive was made.

### Changed

- Release workflow: `actions/attest-build-provenance` v4.2.2 (on
  `actions/attest`, Node 24), pinned to its commit.
- Rust API: `txn::recover` takes the workspace's protected paths
  (`write::protected_paths`) and `txn::Context` has a `protected` field;
  new `txn::local_folder`, `txn::leftover_status`, `util::one_name`,
  `util::base64` and `setup::WindowsTask`.

### Known limitations

- When another commit lands between seogo's last HEAD check and `git
  commit`, seogo's commit exists on the branch for a moment before it is
  put back; hooks (`pre-commit`, `commit-msg`) run for it as for any commit.
  If yet another commit lands on top of it in that moment, seogo's commit
  stays (nothing is taken off the branch) and `seogo commit` reports it as
  an error to resolve by hand.
- The link check on local state folders runs right before each use; a
  folder replaced by a link in between is not caught.
- `seogow.exe` discards seogo's output, for the server and the daily
  commit task alike; the exit code is in the task's last run result. Run
  `seogo serve --http` or `seogo commit` in a terminal to see what failed.
- If seogo is killed in the moment it holds git's `index.lock` (well under
  a second per commit), the lock file stays, as with git itself; remove it
  when no git command is running.

## 0.1.0 (2026-12-19)

First public version.

### Changed before the first release

- `seogo commit` treats a file as unchanged since HEAD when it matches the
  stored blob or the checked-out form, so `core.autocrlf=true` (the Git for
  Windows default) no longer skips seogo's own files or stops `seogo sync`.
- Paths with a Windows 8.3 short name (`GIT~1`, `SEOGO~1.TOM`: `~` and a
  digit) or an invisible character are refused; copy and link sources are
  also checked on their real name on disk.
- Storage rules with `kind` or `min_size` are written as file lists marked
  with a rule id; the lists are the same on every PC (a file listed by
  another PC stays while it is missing here).
- `seogo sync` goes back to the earlier HEAD (`git reset --keep`) when the
  merged result has check errors this PC did not have, and reports
  `new_errors`. A line of an event log or the resource registry that cannot
  be applied is skipped and reported by `check` instead of stopping every
  tool; a write that adds one is rolled back.
- Recovery after a crash never overwrites a person's edit of an existing
  file; the journal stays as `rollback_failed`.
- Built-in secret patterns are named, case-correct and word-bounded, the
  error names the pattern and position, and `settings.secret_builtin =
  false` turns them off.
- `[server] token_file` and `[permissions] room_tokens_file` default to files
  of this workspace (`<config dir>/workspaces/<folder>-<hash>.token` and
  `.rooms.toml`); `seogo init` no longer writes a shared path.
- Confirmation codes are 128 bits of SHA-256 and ignore new ids in paths;
  `seogo approve` escapes control characters and asks for a full "yes" when
  a diff is cut short.
- Errors have one shape: argument and binding errors are JSON tool errors;
  an unknown tool is a JSON-RPC error with the same object in `data`.
- `seogo migrate` inside a workspace writes Markdown owners as
  `<type>:<id>`, so a markdown -> sqlite -> markdown round trip gives the
  same files.
- Dates must be real calendar days; imported memory ids carry 64 bits.
- The managed `.gitignore`/`.gitattributes` block is replaced in place;
  the rest of the file keeps its bytes. `client.toml` is looked up only
  inside the repository, and token files must hold a token.
- `[permissions] confirm` uses the tool names (`node_update:replace`,
  `node_end`, `node_end:purge`, `wiki_page_create`, ...); the old names
  still work and `seogo check` warns. Unknown gates, approval modes,
  groups and roles, bad `secret_patterns` and bundle `wrap` loops are
  config errors.
- Approval codes stay the same between the dry run and the real call when
  the event log records times and event ids.
- `seogo commit` rolls back a crashed transaction first; `seogo sync`
  never commits a person's edit of `.gitignore`/`.gitattributes` and
  builds its block commit in a temporary index.
- Memory lock files live in a `.locks` folder that git ignores by itself;
  memory audit entries carry the hashes before the write; Markdown
  multi-file writes and migrations are all or nothing.
- `seogo memory add --room-token` (or `SEOGO_ROOM_TOKEN`).
- Copy resources never read from protected paths; a `--config` file inside
  the workspace is protected under any spelling; device names and names
  ending in a dot or space are refused.
- Storage rules: a git rule inside an excluded folder, a git rule before an
  lfs rule and extensions in any case now behave as the rules say; the scan
  skips `[settings] exclude` folders that no rule names.
- Read tools use the role of the room a connection is bound to (a role's
  `types` limit only its writes, as documented); the memory
  service is rebuilt when any `[memory]` setting or the time zone changes;
  `workspace_types` lists the memory owner relation (`about`).
- Person fields and documents are refused when they look like a secret;
  the built-in patterns also cover Anthropic, Slack, Google API, GitLab,
  JWT and bearer tokens.
- HTTP: a request with an `Origin` other than this server's loopback
  address is refused (403); the `Bearer` scheme is case-insensitive;
  `/health` and `/bundle` run off the async threads.
- `seogo init`: the `full` preset without rooms can write; the wiki preset
  refuses a memory store instead of writing a config that cannot work.
- Large answers in parts always advance, also inside multibyte text.
- `schema_version = 0` is refused in the local config and setup.toml.
- Autostart tasks are named `seogo-<folder>-<hash>` so two workspaces with
  the same folder name do not share one; `seogo service` quotes paths for
  systemd and escapes them for launchd.
- install.ps1 moves a running `seogo.exe` aside before replacing it;
  install.sh looks up the checksum by exact file name.
- `scripts/leakcheck.py --history` also scans the lines every commit added.
- Recovery checks every journal before acting on it: the local state
  folders must not be links, paths must be safe workspace paths, staged and
  backup names are rebuilt, and a journal it cannot read or trust stops
  every write (`seogo serve` still starts for reads). A write is marked
  `committed` before its journal is removed, so a failed cleanup never
  rolls back a write that was reported as done.
- `seogo migrate` refuses a missing source, an entry that does not parse,
  a folder that cannot be listed or a duplicate id (in either store, also
  with `--force`), and puts the target back when verification fails.
- Token files are only created when missing, never overwritten; server,
  room and client tokens share one format check; secret files must not be
  links or inside the workspace; room tokens are issued under a lock.
- `seogo commit` holds a file someone changed between two seogo writes or
  that has other content staged, commits only the blobs it checked, and
  leaves real index entries someone changed meanwhile alone.
- `.gitignore`/`.gitattributes` that cannot be read, are not UTF-8 or are
  links are an error instead of being treated as empty; `seogo sync`
  updates and commits the blocks under the write lock.
- `scripts/leakcheck.py --staged` reads the index; `sk-...-` keys with
  inner dashes match; findings print the place and rule only.
- List tools take `limit` 1 to 1000 (0 is refused); a first item over
  `max_bytes` is returned with `item_over_max_bytes`.
- The README quick start sets `SEOGO_TOKEN` and shows how to verify the
  installer; release workflow actions are pinned to commit SHAs.
- Recovery, journal saves, memory stage files and local state files never
  open an existing file: temporary files are created new under a random
  name and renamed into place, so a file or hard link placed at a
  temporary name is not written through. Backups and `journal.json` are
  read, and the audit log is appended to, only if they are plain files
  with one name (no link, no second hard link; on Windows too).
- A rollback that cannot finish (during a write or during recovery) and any
  journal already marked `rollback_failed` block every write, `seogo
  commit` and the recovery at server start until a person removes the
  folder; the error lists what was finished before it stopped, and `seogo
  doctor` lists each blocking folder (see docs/write-guarantees.md).
- `seogo commit` gives git the bytes to hash and the commit message on
  standard input; it no longer writes `.seogo/local/expect-blob` or
  `commit-msg.txt`.
- Room tokens are checked by the same rules as they are issued: the token
  file must not be a link, must parse and may hold only valid tokens;
  otherwise it is refused as a whole and the error names the line, not the
  text.
- A Markdown memory store is listed in one walk that also collects listing
  errors; a forced migration or `replace_all` stops on an incomplete
  listing.
- `seogo commit` compares index entries by mode and blob, refuses a
  temporary index with any path it did not check (for example files inside
  a deleted file that became a folder) and keeps a mode-only change staged
  during the commit.
- Rust API (no release had it before): `gitfiles::ensure` returns
  `Option<String>` (the written text) instead of `bool`, and
  `setup::ensure_blocks_in` returns `(file, text)` pairs instead of file
  names. `memory::Backend` has `all_checked`. `txn::fault` exists only with
  the test-only `fault-injection` feature.

### Added

- MCP server over plain files (Streamable HTTP on 127.0.0.1 and stdio):
  graph of nodes from files, folders, JSONL records and append-only event
  logs; relations; checks; context bundles; search; LLM wiki tools.
- Tools: `workspace_types`, `workspace_check`, `node_get`, `node_query`,
  `node_search`, `node_related`, `context_bundle`, `memory_*`, `node_create`,
  `node_update` (`replace=true`), `node_end`, `node_restore`, `node_suspend`,
  `node_resume`, `resource_*`, `wiki_*`. Targets are `id`, bodies `text`,
  lists `ids`; unknown arguments are errors; errors are structured
  (`{"error": {code, message, hint}}`); large answers come in parts.
- Writes: room permissions with tokens bound per connection (headers, then
  the connection URL, then arguments; a mismatch is refused), exact targets
  (id or alias) with candidates on failure, an event field schema,
  protected paths, a transaction journal with recovery
  ([docs/write-guarantees.md](docs/write-guarantees.md)), human approval for
  gated operations (`seogo approve`).
- Memory store: Markdown (one file per entry, versioned frontmatter) or
  SQLite; `seogo migrate`, `import`, `export`, `memory upgrade`.
- Event logs: event ids, recorded time, replay in (date, recorded, id)
  order, effective dates for writes, ULID ids.
- `seogo commit` (only seogo's own changes), `seogo sync` (commit, rebase,
  check; confirmed push, never tags), managed `.gitattributes` /
  `.gitignore` blocks.
- `.seogo/setup.toml`, `seogo setup` (plan, then `--apply`), `seogo doctor`,
  storage rules for heavy files (git, lfs, exclude), `seogo mirror`. The
  commands in setup.toml run only in `seogo setup --apply` after
  confirmation; `doctor` and the plan never run them.
- Per-PC local config for hooks and the mirror folder; repository hooks are
  ignored.
- CLI on clap; `seogo call <tool> --json ARGS`; `seogo check` always prints
  JSON.
- CI: fmt, clippy `-D warnings`, tests on Linux/macOS/Windows without any
  agent client on PATH, MSRV, cargo-deny, leak check; release builds with
  checksums and build provenance attestations.

### Known limitations

- Every call checks the workspace's file times to see whether the graph is
  stale; very large workspaces pay for this walk on each call.
- The SQLite memory store loads the entries it filters in memory; search
  on terms shorter than three characters falls back to a scan.
- A crash in the middle of a Markdown memory write or migration is not
  recovered by itself; the staged `.*.tmp<pid>` files show it
  ([docs/write-guarantees.md](docs/write-guarantees.md)).
- Wiki contradiction candidates are not scoped by folder, and pages without
  an `updated` date use the file time for staleness.
- The scheduled commit (`[commit.schedule]`) stops with the process, not
  on a shutdown signal.
- Linux release builds link glibc dynamically.
- On Windows, `.seogo/setup.toml` commands and local hooks find only `.exe`
  programs; a `.cmd`/`.bat` shim (most npm-installed tools) is reported as
  not installed. Give the full file name (`fakecli.cmd`) instead.
- Numbered ids (`write.id_width`) are "largest + 1": two PCs that add a node
  before a sync pick the same id. `seogo sync` refuses the merge and keeps
  the PC working; give the newer one another id, or let one PC issue ids.
- A file deleted on every PC keeps its line in a size or kind storage list
  until the rule changes. A path rule with spaces is written to
  `.gitattributes` without quotes.
- Write verification reloads the workspace and refuses new event problems;
  relation and bundle checks run only in `seogo check` / `workspace_check`.
- Approvals are a guard against mistakes, not a security boundary: an agent
  that can write workspace files can edit a pending approval. With
  `approval = "code"` the agent has the code from the dry run and can
  approve by itself; only its instructions stop it. Use `terminal` for a
  hard guard.
- The audit log's room and actor are what the caller said; the SQLite
  memory store writes no audit entries; the audit log is not rotated.
- Text search does not apply Unicode normalisation (NFC vs NFD spellings
  differ); time zones are whole-hour offsets (`utc_offset_hours`).
- `seogo bundle` on the command line prints the whole bundle (no parts);
  `context_bundle` splits large answers.
- The daily schedule window does not cross midnight, and a failed run is
  not retried the same day. `seogo call` runs without local hooks.
- `seogo doctor` and `seogo check` run git; use them in repositories you
  trust.
- Local hooks and setup commands run with the workspace as the working
  folder: a local hook that calls a script from the repository trusts that
  script's current content.
- A journal under `.seogo/local/txn/` is local state; seogo checks its
  shape and paths but cannot tell whether a person or another program wrote
  it. Keep `.seogo/local/` out of git (the managed `.gitignore` block does).
- `seogo commit` resets the real index only for paths nobody changed
  (mode and blob) during the commit; there is still a short window between
  that check and `git reset` in which a `git add` of the same path is
  overwritten, and between the last temporary-index check and `git commit`.
- A wiki workspace serves every `**/*.md` file in its sources to its
  readers; keep private drafts out of a served folder.
- The memory group in `[permissions.roles]` gives add, update and forget
  together; there is no add-only memory role yet.
- Paging keeps the first item of a page even when it alone is over
  `max_bytes` (marked `item_over_max_bytes`); there is no per-item summary.
- Interoperability with several MCP clients at once (session resume, large
  streams) is tested only with the bundled test clients.

See [docs/ROADMAP.md](docs/ROADMAP.md) for what is planned.
