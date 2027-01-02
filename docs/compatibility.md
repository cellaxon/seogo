# Compatibility (0.x)

seogo is pre-1.0. Until 1.0:

- **Minor versions (0.x → 0.(x+1)) may break** the CLI, the MCP tool names and
  arguments, or configuration keys. Every break is listed under "Breaking" in
  [CHANGELOG.md](../CHANGELOG.md) with the change to make.
- **Patch versions (0.x.y → 0.x.(y+1)) do not break** anything listed below.
- **Data on disk is protected more strongly than the API.** Files seogo
  writes into a workspace carry a format version, and a newer seogo keeps
  reading older formats:
  - `seogo.toml` and `.seogo/setup.toml`: `schema_version` (currently 1). A
    file with a newer version is refused with "upgrade seogo"; an older one is
    read or migrated with a documented command.
  - memory entries: `format: seogo-memory/1` in each file's frontmatter. The
    earlier one-file-per-owner layout is still read and written;
    `seogo memory upgrade` converts it.
  - event logs and the resource registry are append-only JSON lines; new
    fields are added, existing ones keep their meaning. Ids are never reused.
  - the files of the computers, `.seogo/pcs/<number>.toml`: `format = "seogo-pc/1"`. Unknown keys
    are ignored there, and versions before 0.5.0 do not read or write these files.
  - `<folder>-<hash>.panel.toml` in the config folder of a computer (the panel of personas): `schema_version = 1`. Versions before 0.5.0 do not read it.
  - packs: `format = "seogo-pack/1"` in `pack.toml`, `seogo-checksums/1` in `checksums.json`. Every later seogo reads them, and an older one leaves out what it
    does not know and names it: [pack-format.md](pack-format.md#versions). Versions before 0.6.0 know no packs.
  - backups: `format = "seogo-backup/1"` in `backup.toml` ([pack-format.md](pack-format.md#a-backup-is-no-pack)). Every later seogo reads them.
  - per-computer state under `.seogo/local/` (audit log, commit position, runs, journals,
    approvals) may change between versions; seogo migrates or rebuilds it.
- **Unknown keys are errors** in every configuration file and every tool
  request (not in `pack.toml`), so a typo or a key from a newer version is reported instead of
  being ignored.
- **Minimum supported Rust version (MSRV): 1.100**, checked in CI. Raising it
  is a minor-version change.
- `seogo check` output is JSON; fields are added, not renamed, within a minor
  version.

## Mixed versions

A workspace is often served and checked by more than one seogo: several computers
on one clone, or a computer that upgrades before the others.

- **One HTTP server per workspace folder on a computer, whatever its version.** The
  instance lock (`%LOCALAPPDATA%/seogo/<hash>.lock`, `$SEOGO_STATE_DIR`
  overrides) has the same name in every version, so a 0.2 server refuses to
  start next to a running 0.1 server for the same folder ("a seogo server is
  already running"). Stop the old one first.
- **Settings a newer version adds are errors in an older one** (unknown keys
  are errors). Add them to a shared workspace only when every computer runs the
  version that knows them, and raise `min_seogo` in `.seogo/setup.toml` at
  the same time.
- **What an older seogo says about them** (0.3.0 and later): when it
  cannot read `seogo.toml`, `.seogo/setup.toml` or the local config, it looks
  at `min_seogo` first. Below that version the error starts with the version
  the workspace needs, the version that runs and how to upgrade. Without
  `min_seogo`, or when it is reached, an unknown key is still an error, which
  adds that the key is a typo or a setting of a newer seogo. Up to 0.2.1 the
  error is only `unknown field`, whatever `min_seogo` says: upgrade that computer.
- `min_seogo` alone does not stop an older seogo that can read every setting:
  servers keep working, `seogo doctor` reports an error and `seogo setup`
  refuses to run.
- **Which computers are older?** `seogo doctor` lists the `other PCs` with their versions, those that sent something with
  0.5.0 or newer ([config.md](config.md#other-pcs)). The list is not complete: ask about the others.
- **A persona without a document that `require_docs` asks for** stops a room up to 0.4.0. From 0.5.0 on only the first of `docs` does, so the same
  folder may prepare a room on one computer and refuse it on an older one, and `seogo check` there reports an error.
- **A photo that was [kept](config.md#keeping-a-photo)** (0.5.0) is a photo like every other for 0.4.0. It reads a `store` in a kind with `mode = "link"` and does
  nothing with it, and it leaves the `_from` of a line alone.
- **A video or a preview** (0.5.0): 0.4.0 leaves `_media` and `_parts` of a line alone too, and `node_get` there shows them as they are. It knows nothing of the
  preview: its lists have no `preview`, and it may register the picture as a file of its own. It still refuses to register a file over `max_bytes`.
- **`<!-- seogo:everyone -->` in a room's document** (0.5.0: a question to everyone is answered by everyone) is only a comment for 0.4.0: there the one who
  answers first gets such a question.
- **Per-computer settings and state** (`[idle]` in the local config, the call log,
  `.seogo/local/`) never reach the other computers.

Settings added in 0.2 (0.1.x refuses them):

| setting | file | shared |
|---|---|---|
| `memory.sqlite_sync` | `seogo.toml` | yes |
| `[agents]` | `.seogo/setup.toml` | yes |
| `[idle]` | local config (per computer, outside the workspace) | no |

Added in 0.2.1 (0.2.0 refuses them):

| setting or argument | where | shared |
|---|---|---|
| `[[wiki.areas]]` | `seogo.toml` | yes |
| `wiki_page_create` `area`, `dir`, `frontmatter` | MCP tool arguments | n/a |
| `wiki_page_update` `expect_sha`, `body_only`, `refresh_updated` | MCP tool arguments | n/a |
| `wiki_page_move` | MCP tool | n/a |
| `wiki_page_move` in `[permissions] confirm` | `seogo.toml` | yes |

Added in 0.3.0 (0.2.1 refuses them):

| setting or argument | where | shared |
|---|---|---|
| `request_id` | MCP tool argument of every write tool | n/a |
| `warn_bytes`, `rules_on_demand`, `docs_on_demand` in `[[bundles]]` / `[[bundles.cases]]` | `seogo.toml` | yes |
| `context_bundle` `mode="size"` | MCP tool argument | n/a |
| `[requests]` | local config (per computer, outside the workspace) | no |

Added in 0.4.0 (0.3.1 refuses them):

| setting or argument | where | shared |
|---|---|---|
| `[accept]` | local config (per computer, outside the workspace) | no |
| `on_conflict` in `[hooks]` | local config (per computer, outside the workspace) | no |
| `workspace_flush`, `write_resolve`, `workspace_undo`, `workspace_guide` | MCP tools | n/a |
| `[files]` | `seogo.toml` | yes |
| `file_find`, `file_read` | MCP tools | n/a |
| `[[resources.catalogs]]` | `seogo.toml` | yes |
| `where`, `pick`, `text`, `describe`, `history` in `resource_list` | MCP tool arguments | n/a |
| `single`, `use`, `fields`, `owner_fields` in `[[resources.kinds]]` | `seogo.toml` | yes |
| `fields`, `catalog` in `resource_register`; `ids`, `fields`, `status`, `add`, `checked`, `expect_sha` in `resource_update` | MCP tool arguments | n/a |
| `not_in_bundles` in a `sections` source | `seogo.toml` | yes |
| `[persona]` | `seogo.toml` | yes |
| `layout` in `[[bundles]]`, `people`, `max_basics` and `lead_where` in `[[bundles.cases]]` | `seogo.toml` | yes |
| `warn_member_bytes` in `[[bundles]]` and `[[bundles.cases]]`; `pick_random`, `recent_memories`, `memories_always` and `memories_on_demand` in `[[bundles.cases]]` | `seogo.toml` | yes |
| `lead_from` and `rules_from` in `[[bundles.cases]]` | `seogo.toml` | yes |
| `keeper` in `[persona]` and in `[[bundles.cases]]` | `seogo.toml` | yes |
| `workspace_keeper` | MCP tool | n/a |
| The group `workspace` in `[[permissions.roles]]`, `workspace_keeper` in `[permissions] confirm` | `seogo.toml` | yes |
| `for`, `pick` and `have` in `context_bundle` | MCP tool arguments; `--for`, `--pick` and `--have` of `seogo bundle` | n/a |
| `list` in `[types.sources.write.fields]` | `seogo.toml` | yes |
| `node_query`, `resource_get` | MCP tools: not listed any more (`node_get` does the same), still answer in 0.6.4, with a `deprecated` note, and go away in a later version | n/a |

Added in 0.5.0. No setting that you need is new: 0.4.0 reads every folder, unless its `seogo.toml` has the first line of this table.

| setting or argument | where | shared |
|---|---|---|
| `node_rename` in `[permissions] confirm` | `seogo.toml` | yes; 0.4.0 refuses it (not needed: `node_update` there holds for it too) |
| `memory = "private"` in the record of an owner | `seogo.toml` | yes; 0.4.0 reads over it, see [going back](#going-back-from-050-to-040) |
| `.seogo/moves/<number>.json`, `_former` in a line of an event log | files of the workspace | yes; 0.4.0 does not read them |
| `.seogo/pcs/<number>.toml` | files of the workspace | yes; 0.4.0 does not read them |
| `node_rename` | MCP tool | n/a |
| `checked`, `name`, `pictures`, `media`, `preview` in `resource_register`; `preview` in `resource_update`; `purge` in `memory_forget` | MCP tool arguments | n/a |
| `*.receive.toml`, `*.panel.toml` | beside the local config (per computer, outside the workspace) | no |

Added in 0.6.0. No setting is new, and 0.5.0 reads every folder.

| setting or argument | where | shared |
|---|---|---|
| `_from_pack` in a line of an event log and of the registry | files of the workspace | yes; 0.5.0 and 0.4.0 pass over it |
| `after` and `swaps` in `.seogo/local/rename-<number>.json` | the state of this computer | no; without `after` the file is about a change of a name |
| `.seogo/pack-map.toml` ([what for](config.md#a-pack-for-others)) | file of the workspace | yes; 0.5.0 and 0.4.0 pass over it |
| `<!-- seogo:faces -->`, `<!-- seogo:no-faces -->`, `<!-- seogo:chosen -->` in the text of a rule or a room | files of the workspace | yes; comments for 0.5.0 and 0.4.0 |
| `seogo pack import`, `seogo pack export`, `seogo backup`, `seogo restore`, `seogo init --pack`, `all` and `one` for `seogo init --starter`, `seogo setup --json` | commands | n/a |

Added in 0.6.1: only the topic `panel` of `workspace_guide` and `seogo guide`. No setting and no format is new, and 0.6.0 reads every folder.

Added in 0.6.2: `--answer-first`, `--weekly` and `--weekly-at` for `seogo setup`, `--needs-look` for `seogo summary`, `--hidden-memories` for `seogo backup`, and `room_changed` in the answer of a tool. No setting and no format is new, and 0.6.1 reads every folder.

Added in 0.6.3: nothing. No setting, no command and no format is new, and 0.6.2 reads every folder.

Added in 0.6.4: `--compact-hook` for `seogo setup`, the command `seogo hook claude`, `have=[]` for `context_bundle`, and `<folder>-<hash>.compact-hook-off.txt` beside the record of the connections (per computer, outside the workspace; 0.6.3 passes over it).
No setting and no format is new, and 0.6.3 reads every folder.

Added in 0.7.0: the steps `other-pc-look`, `other-pc-connect`, `other-pc-work`, `other-pc-see`, `other-pc-helper`, `other-pc-person`, `other-pc-back`, `other-pc-role` and `other-pc-copy` of the topic `other-pc` in `workspace_guide` and `seogo guide`.
With `--from <bot>` the command `seogo guide other-pc-role` writes the message for a helper into `.seogo/local/helper/` (per computer; one older than a day is deleted when the next is written); `--person`, `--home`, `--label`, `--speaks`, `--doc`, `--no-face` and `--daily <HH:MM>` belong to it. In the instructions of the helper this text stands between the lines `<!-- helper:begin -->` and `<!-- helper:end -->`. No setting and no format is new for it.
`to-tell.md` and `told.md` are notes of the helper in its own folder on the other computer; seogo does not read them.
The section in the instructions of a connected bot has one point more; `seogo setup` shows it, and `seogo setup --apply` writes it.

Also in 0.7.0, for pictures. No setting is new, and 0.6.4 reads every folder.

| setting or argument | where | shared |
|---|---|---|
| `face` and `made` in `resource_register` (also in `pictures`) and `resource_update` | MCP tool arguments | n/a |
| `_face`, `_made` and `source` in `_parts` in a line of the registry, and the `.svg` beside a webp ([what for](config.md#pictures-from-an-svg)) | files of the workspace | yes; 0.6.4 passes over the first two and takes the source along, see [going back](#going-back-from-070-to-064) |
| `.seogo/local/drafts/`, `.seogo/local/picture-agent.json`, `.seogo/local/newface/` ([what for](config.md#somebody-new)) | the state of this computer | no; 0.6.4 leaves them alone |
| `seogo newface` and the topic `newface` of `workspace_guide` and `seogo guide` | command, MCP tool argument | n/a |
| the kind `expression` in new folders ([what for](config.md#the-kind-for-expressions)) | `seogo.toml`, the registry | yes; a kind like any other for 0.4.0 and later |
| `<!-- seogo:no-expressions -->`, `<!-- seogo:expressions -->` in the text of a rule or a room | files of the workspace | yes; comments for 0.6.4 |
| `expression-<number>` and `expression` in a [pack](pack-format.md#pictures) | `pack.toml` | n/a; 0.6.4 leaves them out and takes the rest |

**A kind of your own with the name `expression`**, `mode = "copy"` and a field `expression` has one active file for each name and owner from 0.7.0 on: of several, the latest counts, and `seogo check` names the others. A new one needs [a name that answers can use](config.md#the-kind-for-expressions), an SVG becomes a webp, and the card names those of a persona. No file is changed. To keep them all in use, give the kind another name.

An SVG given as `source` for a portrait, a reference or a kept photo becomes a webp from 0.7.0 on. 0.6.4 copies it as it is, and refuses it for a kept photo.

**Upgrade the server together with the command.** `seogo call` and `seogo memory add` hand their
work to the running server. A server of 0.2.1 or earlier does not take it: `seogo call` writes then
end with the error `server_refused` and nothing is written, and `seogo memory add` queues the entry
(exit code 2), until the server is restarted with the new version. `--direct` writes without the server, as earlier versions did. Reads
fall back to the files. The same goes for a stdio server of this version next to an older HTTP server
(`seogo serve --direct` writes without it).

How to replace a running server, and how to go back, step by step: [release-checklist.md](release-checklist.md).

**Older versions next to this one.** Every version takes `.seogo/local/write.lock` for node, wiki and
resource writes, commit and sync. Memory writes of 0.2.1 and earlier take only the owner's lock, so they
do not wait for a commit or sync of another process; two memory writes still never overwrite each other.

A config without `[[wiki.areas]]` behaves as before. A room whose agents use
the new tool arguments needs a server that knows them; an older server
answers `invalid_argument` (unknown field).

### Upgrading from 0.4.0 to 0.5.0

`seogo sync`, also the one of a daily job, now puts the new commit together in a copy instead of running `git rebase` in the folder. So:

- **It stops, and `git pull --rebase` by hand goes on,** when what comes has symbolic links, submodules, files in `.seogo/local/`, a file that becomes a folder, or names that differ only in capitals.
- **A folder without all files of the repository (sparse checkout, `skip-worktree`) cannot be synced any more** when the remote has something new. Check it out completely (`git sparse-checkout disable`), or pull by hand.
- It stops when commits of this folder were taken out of the remote (a push with force), instead of putting them on top again.
- It needs free space in the state folder of this computer: all files that git has, plus 500 MB.

### Going back from 0.7.0 to 0.6.4

`seogo update --back`, or install 0.6.4 and restart the servers. Nothing has to be undone first.

- A picture from an SVG is a webp like every other. The SVG beside it goes along when a name changes, and is in every backup, also in one with `--pictures none`. `resource_delete` with `purge` leaves it behind, and `replace_with` does not change it; 0.7.0 then says that the source is `old`. When the old name stands in the SVG, e.g. in a remark, `node_rename` of 0.6.4 writes the new one there; the picture stays as it is.
- Somebody who is [not finished](config.md#somebody-new), and the way back to a [set of pictures from before](config.md#pictures-for-somebody-here), wait in `.seogo/local/newface/`; 0.6.4 does not know the command. With 0.7.0 it goes on.
- The small faces are cut as before, without the chosen square. It counts again with 0.7.0.
- `seogo pack export` asks again how a picture was made.
- The section in the instructions of a bot has a newer version; 0.6.4 leaves it as it is and says so. It names the topic `other-pc`, which 0.6.4 has too, without the steps for another computer. A helper on another computer is a bot of Orca and stays, also with the persona it speaks as; 0.6.4 cannot send another one or bring them home.
- Expressions stay registered, and answers have the plain face. 0.6.4 does not know that there is one of each: when it registers another smile, both are in use, and 0.7.0 takes the later one. It takes any text as the name; `seogo check` of 0.7.0 tells which ones no answer can use. `seogo backup --pictures portraits` and packs of 0.6.4 are without them.

### Going back from 0.6.4 to 0.6.3

`seogo update --back`, or install 0.6.3 and restart the servers. The formats are the same, and nothing has to be undone first, also with [answered writes](write-guarantees.md#writes-that-are-answered-first) turned on.

- The [hooks for long chats](config.md#connections) in the Claude settings of a bot stay and do nothing: 0.6.3 does not know `seogo hook`, and their command ends without an error all the same, so chats are compacted as before. `seogo setup --connect none` of
  0.6.3 does not take them out. To have them gone, run `seogo setup --apply --compact-hook off` before you go back, or delete the two entries with `seogo hook` by hand.
- The section in the instructions of a bot has a newer version; 0.6.3 leaves it as it is and says so. It still works.
- `context_bundle(name="room", ...)` with `ids`, `for` or `pick` brings the whole room again.

### Going back from 0.6.3 to 0.6.2

`seogo update --back`, or install 0.6.2 and restart the servers. The formats are the same, and nothing has to be undone, also with [answered writes](write-guarantees.md#writes-that-are-answered-first)
turned on: either version saves what the other one answered. 0.6.2 has the errors that are named in the [changelog](../CHANGELOG.md#everything-063) again.

### Going back from 0.6.2 to 0.6.1

In this order, with 0.6.2 still installed for the first two:

1. `seogo setup --apply --answer-first off`, when you turned it on. It saves what waits; go on when it says that it is done.
2. `seogo setup --apply --weekly off`, when you turned it on.
3. `seogo update --back`, or install 0.6.1 and restart the servers.

Nothing is lost without the first two. The formats are the same, also of the log of [answered writes](write-guarantees.md#writes-that-are-answered-first): either version saves what the
other one answered (tested with the released program). 0.6.1 does not know `seogo setup --answer-first`; what it wrote, `mode` in `[accept]` of the local config, is known since 0.4.0 and can stay.
0.6.1 has the errors that are named in the [changelog](../CHANGELOG.md) for writes that are answered first. That is what the first step is for.

A [weekly job](config.md#connections) in Orca runs a command that 0.6.1 does not know. Its check beforehand fails, so Orca skips it without a word and starts no agent. 0.6.1 does not take it for the daily job, and `seogo setup --connect none` of 0.6.1 does not
remove it. When the second step was forgotten, remove it in Orca.

### Going back from 0.6.1 to 0.6.0

`seogo update --back`, or install 0.6.0 and restart the servers. The formats are the same, and nothing has to be undone. The section that 0.6.1 wrote into the instructions of a bot has a newer version; 0.6.0 leaves it as it is
and says so. It still works: only its topic `panel` is not there in 0.6.0 (`seogo setup --panel "<name>"` is). To go on to 0.5.0, read the next part too.

### Going back from 0.6.0 to 0.5.0

`seogo update --back`, or install 0.5.0 and restart the servers. The formats are the same. Personas, rooms and pictures that came with a [pack](config.md#a-pack-of-somebody-else) are like all others for 0.5.0 (tested with the released
program, in markdown and SQLite). An import that was ended in the middle is finished by the next write of 0.5.0 too, and its `workspace_undo` takes a whole one back; the reason that it writes into the archived facts is then
that of a change of a name, and it also archives a fact that somebody changed since. 0.5.0 puts no faces above answers. The section that seogo 0.6.0 wrote into the instructions
of a bot has a newer version; 0.5.0 leaves it as it is (`newer`). The folder `pack/` in the state folder of the computer and `.seogo/local/pack/` can stay or be deleted.

A folder that `seogo restore` made is one like every other for 0.5.0 (tested with the released program). 0.5.0 cannot read a backup: put it back with 0.6.0 before you go, or unpack the zip and take the files out of `workspace/`. When a `seogo restore --people` was ended in the
middle, run `seogo check` with 0.6.0 first: 0.5.0 would bring the missing memories, but not the newer versions of those that are here.

**A `seogo restore --people` that brought only memories, because the personas were here already, has to be undone with 0.6.0, before you go back.** `workspace_undo` of 0.5.0 says `ok` for it and changes nothing. One that brought personas too is undone by 0.5.0 as well.

### Going back from 0.5.0 to 0.4.0

`seogo update --back`, or install 0.4.0 and restart the servers. The formats are the same, in the workspace and in `.seogo/local/`, also with `[accept]`. 0.4.0
does not read `.seogo/pcs/`, `.seogo/local/pc.json`, `.seogo/local/index-behind.json`, `index-follows.json`, `own-commits.json`, `receive-state.json`, `moves-done.json`, `moves-names.json` and `moves-registry` there, `.locks/<db>.damaged.jsonl` beside a memory database, `<config dir>/pc-id`, `<config dir>/workspaces/*.receive.toml` (it does not receive), nor in the state folder `*.start.json` and `programs/`; they can stay.

**While `.seogo/local/receive.json` is there**, a `seogo sync` was ended in the middle of changing the folder. 0.4.0 does not know that file: the files that are new already look like changes of a
person, and its sync stops. Nothing is lost. Run `seogo check` with 0.5.0 first; it finishes that.

**After a [change of a name](config.md#changing-a-name)** 0.4.0 finds nobody by a former name, and does not move files that git does not have when the change comes from another computer: photos
stay in the folder with the old name, and when that is the folder of a persona, its sync says that the persona is there twice and takes nothing until it is upgraded again. When a change was
ended in the middle, 0.4.0 refuses to write; run `seogo check` with 0.5.0 first, which finishes it (`.seogo/local/rename-*.json` are the memories that are left).
A change of a name cannot be undone with 0.4.0: it refuses and writes nothing. Undo it with 0.5.0, before you go back or after you upgrade again.

0.4.0 deletes a file that others took out of git, as `git pull` does.

**With [private memory](config.md#private-memory)** 0.4.0 reads the folder and does not know that an owner is private. Its commits and pushes still have no private
file, because the two ignore rules hold for every program (tested with the released 0.4.0, also with SQLite). Leave both rules where they are. What only 0.5.0 does: 0.4.0 names the owner of such
a write in the commit message (never the text), shows the texts in searches, `workspace_undo` and `memory review`, puts them into `seogo export`, does not
delete one for good, and copies them to a mirror when the rules in `.seogo/setup.toml` mark that folder as `exclude`. With `[accept]` its log has the text until it is saved.

These parts of `seogo update` stay as they are, because an installer and other versions rely on them: `--from <folder>` with an archive and its
`SHA256SUMS`, `--into <install folder>`, and the exit codes 0 (done), 1 (failed) and 3 (only shown). Its texts and its JSON may change.
Of its own files, a later version may add fields to `<install folder>/.seogo-update/run.json` and `<state folder>/programs/*/program.json`: 0.5.0 passes over those
it does not know. A version that changes the fields that are there has to raise the version that it goes back to (`OLDEST_SEOGO`).

### Going back from 0.4.0 to 0.3.1

The workspace files keep their formats. **0.3.1 reads nothing in a workspace whose `seogo.toml` has a setting that came
after it:** `[files]`, `[[resources.catalogs]]`, `single`, `use`, `fields` and `owner_fields` of `[[resources.kinds]]`, `[persona]`, `list` of a field, `not_in_bundles` of a `sections` source, and of bundles `layout`,
`people`, `max_basics`, `rules_from`, `lead_where`, `lead_from`, `keeper`, `pick_random`, `recent_memories`, `memories_always`, `memories_on_demand` and `warn_member_bytes`; also the group `workspace` in `[[permissions.roles]]` and `workspace_keeper` in `confirm` of `[permissions]`. A folder made with `seogo init --preset personas` may have both. Remove them first, put `min_seogo` back, and share that with the other computers. When the local config has neither
`[accept]` nor `on_conflict` in `[hooks]`, then install 0.3.1 and restart the servers. Otherwise ask the rooms to pause their writes and do this first, in this order, **while 0.4.0
is still installed**:

1. Run `seogo flush --stop`. With another exit code than 0 do not go back: the error names the writes that are not in the files.
2. Look at `conflicts` in its answer. **It can be more than 0 although the exit code is 0 and `left` is 0:** when someone else
   changed the same lines, saving keeps an answered write aside instead of putting it into the files. Settle them with `write_resolve`
   (it works after step 1 too), and do not go back before `seogo flush --stop`, run once more, says `"conflicts": 0`. 0.3.1 does not know
   `.seogo/local/conflicts/` and does not mention it.
3. Remove `[accept]`, and `on_conflict` in `[hooks]`, from the local config; 0.3.1 does not start with them. Then install 0.3.1
   and restart the servers.

Without step 1, 0.3.1 and earlier refuse every node, wiki and resource write and `seogo commit` while answered writes wait,
and name the folder of the waiting writes. They do not refuse memory writes. **Do not delete the folder
`.seogo/local/txn/accept-log`**, although the end of that error speaks of deleting a folder: install 0.4.0 again and start with step 1.
To go back further, do this first and then the steps below.

What 0.4.0 adds to the files is read over: `_checked` and the values of `fields` in the resource registry, and `before_lf` in the audit log. 0.3.1 does not
ask for `expect_sha`, so it writes over a checked description, and after the next upgrade the check stands at the new text. `local_only` means nothing
to it: `seogo commit` of 0.3.1 commits copied files of a kind with `local_only = true` unless git ignores them, and leaves registered files of a kind with
`local_only = false` to `git add`.

### Going back from 0.3.1 to 0.3.0

There is no setting to remove and nothing to convert: install 0.3.0 and restart the servers. Three things:

- If `seogo sync` stops with `deleted_but_there`, put that right first, as its message says: 0.3.0 does not look for it and may push
  the commit.
- **0.3.0 has the fault again that 0.3.1 corrects**: on Windows a `git commit` that takes longer than two minutes can end in a
  commit without any file. Turn a nightly commit off, or look at its commits before a push. Such a commit of
  0.3.0 may have no note, and 0.3.0 does not look for files it deleted by mistake.
- 0.3.0 cannot commit while a file `.seogo/local/commit-index.lock` or `commit-index-real.lock` is there. 0.3.1 removes such a file
  of an earlier version only a day after it was made. When no git is running, delete it.

`.seogo/local/commit-failed.json` and files `commit-index-*` there can stay; 0.3.0 does not read them.

0.4.0 also adds `runs.jsonl` and `runs.1.jsonl` there (the runs of commit and sync), and `mirror-seen.json` and `mirror-last.json` (what the mirror compared, and how its last run ended). Older versions do not read them; they can stay.

### Going back from 0.3.0 to 0.2.1

The workspace files keep their formats, so there is nothing to convert. 0.3.0 adds files under `.seogo/local/` that
0.2.1 does not read (`held-commits.json`, `writer.json`), and a folder of request numbers in the state folder; they
can stay. From 0.3.1 the steps are the same. Ask the rooms to pause their writes, then do this in order, **while 0.3.0 is still installed**:

1. Remove the 0.3.0 settings above, and put `min_seogo` back.
2. **Look for commits that are held back.** 0.2.1 does not know `.seogo/local/held-commits.json`, and its
   `seogo sync --push` pushes a commit that 0.3.0 held back because a git hook had added other files to it. When
   `commits` in that file is not empty, run `seogo sync` with 0.3.0, without `--push` (it takes in what is new on the
   remote; `--dry-run` does not look at these commits). If the answer has `held_commits`, a person looks at them first
   and takes out what must not be pushed. If it has `"ok": true` and no `held_commits`, go on: the file keeps its entry
   for a commit that was corrected already. With `"ok": false` for another reason these commits were not looked at yet.
3. **Finish a rollback that is not done.** While `.seogo/local/txn/` holds one, 0.2.1 refuses every node, wiki and
   resource write and `seogo commit`, also after a restart. `seogo doctor` names the file: close it in the other program
   and make a node or wiki write, or start the server again, with 0.3.0. The folder is then empty.
4. Write what is queued: `seogo memory pending --apply` ends with `"left": 0`. With sqlite memory, stop the server
   cleanly so that it writes its changes to the database; the export folder is not kept up to date by 0.2.1.
5. Stop all servers. **Look into `.seogo/local/txn/` once more**, because a write may have come in meanwhile: when it is
   not empty, start the 0.3.0 server again, which finishes the rollback, and stop it.
6. Install 0.2.1 and start the servers. The steps with their commands:
   [release-checklist.md](release-checklist.md#3-go-back).

Agents must not send `request_id` to 0.2.1; it answers `unknown field`.

### Going back to 0.2.0 or 0.1.1

Going back from 0.2.1 to 0.2.0 needs no data change: remove
`[[wiki.areas]]` and `wiki_page_move` from `seogo.toml` first (and put
`min_seogo` back), then install 0.2.0 and restart the servers.

Going back from 0.2 to 0.1.1 needs no data change: 0.2 writes no new format
into the workspace. Remove the 0.2 settings above first, write or apply what
0.2 queued (`seogo memory pending --apply`; with the sqlite backend stop the
server cleanly so it writes its changes to the database file), then install
0.1.1. See [upgrade-0.2.md](upgrade-0.2.md#going-back-to-011).

After 1.0 the usual semantic versioning applies.
