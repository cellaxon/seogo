# Changelog

All notable changes. Versions follow [docs/compatibility.md](docs/compatibility.md).

## Unreleased

- **"Make me somebody new."** Say that in a chat, and your agent leads you there in about five questions: what they should look like, which of three drawings it should be, a name that fits the face, and one last yes to everything. It draws the whole body, three expressions and a scene as well, or takes pictures of your own. Skip what you don't want, ask for
  changes at any point, and stop and go on another day. Nothing is in your folder before that last yes ([more](docs/config.md#somebody-new)).
- **Pictures for the people you have.** "Make pictures for Ben" or "expressions for everybody who has none" makes only what is missing, after the portrait that is there. "Make the drawings into real pictures" makes a whole new set beside the old one and puts it in place after your yes; the old one is kept, and comes back when you say so.
  For a real person nothing is drawn or made: only the pictures you give are used ([more](docs/config.md#pictures-for-somebody-here)).
- **Your own pictures, all at once.** Give a whole set in any order. Your agent says for each one what it is good for and how well it fits, good, usable or weak, and asks once; "3 is surprise" or "leave 5 out" is enough to change it ([more](docs/config.md#pictures-of-your-own)).
  The first interview says once that pictures can be made, when the chat can show them.
- **Pictures by an agent that can make them.** With a bot in Orca, the pictures of somebody new can come from Antigravity or Codex on your computer: an illustration, or a realistic picture of somebody made up, with the same face in the whole body, the expressions and the scene. Your bot finds out which one is there and says who makes them before the first picture.
  One set is of one kind, never a mix. When a limit is reached before the first picture, it draws the candidates itself; after that it says why, and you use what is there and get the rest later, or begin again with another agent or as a drawing. seogo itself starts nothing and uses no network ([more](docs/config.md#pictures-by-another-agent)).
- **An agent can draw a persona.** One that can write SVG draws somebody whom you made up when you ask for it: seogo makes a webp of it, which chats and the panel show, and keeps the SVG beside it for later changes. The agent looks at the picture before you see it. A script, text, a picture or an address in an SVG is refused,
  with its place ([more](docs/config.md#pictures-from-an-svg)).
- **A persona answers with a face that fits.** Somebody with a portrait can have expressions, such as smile, thinking and surprise. The room card names them, and whoever answers takes one when the mood is clear, otherwise the plain face. For a persona that an agent drew, only the eyes, brows and mouth change. They are on for whoever has some;
  "leave out the expressions" turns them off for a room or everywhere, and the faces stay ([more](docs/config.md#expressions)). New folders have a place for them; in yours the bot offers it. Nothing changes before you register one.
- **The small face shows the face.** With `face` you or your agent choose the part of a portrait that chats and the panel show small. Without it nothing changes ([more](docs/config.md#face-and-made)).
- **How a picture was made** is kept with it (`made`: `drawn`, `generated` or `photo`), and `seogo pack export` does not ask for it again.
- **Going back to 0.6.4** needs no step before ([more](docs/compatibility.md#going-back-from-070-to-064)). `resource_update` and `resource_register` have the new arguments `face` and `made`; an SVG given as `source` for a portrait or a reference becomes a webp now, where it was copied as it is.
- **Several computers:** the docs, and agents that ask `workspace_guide(topic="other-pc")`, now recommend one computer with the bot, the folder and seogo, from which the bot starts work on the others through Orca's remote connection ([more](docs/clients/orca.md#several-computers)). One repository on several computers stays supported.
- **The bot leads you there.** Say "I want to use my other computer, too" in the chat: the bot looks for itself which computers are connected and what is missing, and gives one step at a time, from the connection to a small first job there that only reads.
  You can stop and go on another day. The access link goes into Orca's settings and never into the chat. At the end of the first interview a bot in Orca says once that this is possible.
  The steps are parts of the topic `other-pc` of `workspace_guide` and `seogo guide`; no setting and no format is new.
- **"Show me how it looks on my other computer."** The bot opens a web page there and shows you the picture. For desktop programs it can propose a helper, a bot that lives on that computer, does there what your bot asks, and sends pictures back. Nobody has to have one. Its rules are instructions, no lock ([more](docs/clients/orca.md#see-how-it-looks-there)).
  The instructions of a bot have one new point for it: for a bot that is connected already, run `seogo setup`, then `seogo setup --apply`, once.
- **Send somebody along.** The helper on your other computer can speak with you as one of your personas: your bot suggests up to three who fit, or you say "send Ben to my laptop". How Ben speaks, the name label and the small face go along, after your yes; memories, what is known about you and the rules of your rooms stay. Another one can go instead, and Ben can come home ([more](docs/clients/orca.md#see-how-it-looks-there)).
  What you tell Ben there comes back into the memories here: with the answers of the helper, and once a day by itself if you want that. Nothing leaves the helper's file before it is written here, also when Ben comes home.
- The call log says how long a call read files before its write (`read.files`): one call registers as many files of a folder or a list as it can read in 20 seconds, and this time was in no step.
- **The notices of the libraries** in the programs are in the repository and in every download: `THIRD-PARTY-LICENSES.txt`.

## 0.6.4 (2026-12-30)

Less text in a conversation: another persona comes without the room, and a chat that was compacted knows what to keep and goes on with the same personas.
No format changes, no new setting, and 0.6.3 reads every folder.

### Changes to make

- **On every upgrade:** `seogo update`, or the usual line of the installer ([README](README.md#quick-start)). Then let the rooms reconnect. A server that was started by hand is left alone; restart it yourself.
  `min_seogo` can stay as it is.
- **Going back to 0.6.3:** `seogo update --back`. Nothing has to be turned off before ([more](docs/compatibility.md#going-back-from-064-to-063)).
- **With a bot in Orca that is connected already:** run `seogo setup`, then `seogo setup --apply`, once. An upgrade alone changes neither the instructions of the bot nor its settings. The plan shows the new instructions and, for a bot that runs Claude,
  two new hooks for its Claude settings. The hooks are on unless you say `--compact-hook off`.
- **If you copied the [example settings for Claude Code](adapters/claude-code/.claude/settings.json):** copy the hooks again, all three. With only the old one, a compacted chat gets the room as it did, and nobody says what the summary should keep.
- **An agent or a script that calls `context_bundle(name="room", ...)` with `ids`, `for` or `pick`** gets only the personas now. For the room as well: `have=[]`, or the bundle that prepares the room (`session`).
- **A script that runs `seogo pack export`, `pack import` or `restore --people`** gets the exit code 1 when seogo asks something back (`needs`), as from `seogo backup`. It was 0, though nothing was made.

### <a id="everything-064"></a>Everything

- **Another persona comes without the room.** Agents asked for one persona after another and got the room's document and its rules with each. The room card now names a short call for that, which brings only the
  personas, several at once if need be ([more](docs/config.md#who-speaks)). It works for a persona of another room too: the rules stay those of the chat, and when an agent asks in the wrong room, the error has the call that brings the persona.
- **What a long chat keeps.** When an agent program replaces a long chat with a summary, seogo says what belongs into it and that the room is prepared again afterwards, once and with everybody who was speaking: in the
  instructions of a connected bot, and for one that runs Claude Code with two hooks that `seogo setup` puts in. A room can say it for itself, in a section `When this chat is compacted` ([more](docs/config.md#when-a-long-chat-is-compacted)).
- New: `seogo setup --compact-hook on|off`, and `seogo hook claude`, which the hooks run.
- **Several who are called together** are known for certain in more ways: in Korean with a particle and a word that calls ("both come here", "I want to talk with ..."), in English with "both of you". Where the sentence goes on ("... is here"), nobody is called. When a call isn't certain, the room card has the
  ready call for whom the message may mean.
- `seogo update` in a `[hooks]` command of a server was refused only while that hook ran. One that took longer than a minute, on a busy computer, was stopped, and the update it had started ended the server. It is refused now, too.
- `seogo update` says what it is doing when looking at the servers and folders takes longer than a few seconds.
- `seogo guide` and the instructions of a bot say "computer" where they said "PC".

## 0.6.3 (2026-12-29)

The first steps lose nothing on the way, a new folder is quiet, and answered writes go on after an error inside seogo.
No format changes, no new setting, and 0.6.2 reads every folder.

### Changes to make

- **On every upgrade:** `seogo update`, or the usual line of the installer ([README](README.md#quick-start)). Then let the rooms reconnect. A server that was started by hand is left alone; restart it yourself.
  `min_seogo` can stay as it is.
- **Going back to 0.6.2:** `seogo update --back`. Nothing has to be turned off before ([more](docs/compatibility.md#going-back-from-063-to-062)).
- **A script that looks for the sentence of an error or of `seogo doctor`** has to look for "computer" where it said "PC". The names of the checks (`PC name`, `other PCs`), JSON keys, options and error codes stay.
- **A script that reads the text of `seogo doctor --format text` or `seogo summary`** gets it in the language of the folder now, unless it says `--lang` or sets `SEOGO_LANG`. JSON stays as it is.

### <a id="everything-063"></a>Everything

- **Enter at a question of `seogo init` no longer drops what was chosen before.** Whoever chose a bot and then pressed Enter at the question for the language ended without a connection, and nothing said so. Enter now takes the
  usual answer, which is shown: the language of the folder, the first room. A question also takes the word of an answer in place of its number, and what is not taken is told why.
  A line says that seogo waits for the server, and "Next:" and the notes at the end are in the language of the rest.
- **On Windows the installer downloads much faster.** Windows PowerShell draws a progress bar that makes the download many times slower; the script leaves it out. The window that ran it keeps its own setting.
- **The weekly look is quiet in a folder in which nobody wrote yet,** new or just cloned: `seogo summary --needs-look` ends with 3 there, and no agent starts. A log that is lost or cannot be read is still something to look at
  ([more](docs/clients/scheduling.md#once-a-week-what-somebody-should-look-at)). The plan of `seogo setup --weekly on` now says first on which day, when and where, and with which commands to stop or move it.
- **`seogo doctor` and `seogo summary` speak the language of the folder,** as `seogo init` and `seogo setup` do. `--lang` and `SEOGO_LANG` come first, as before.
- With writes that are answered first:
  - An error inside seogo (a bug) could end the thread that saves, without a word: what was answered was safe in the log, but got into the files only after a restart. Now it is tried again, all other writes are saved, and the
    answers of the next writes, the state of the server and `seogo doctor` say that there was one. `seogo doctor` also says when the running server cannot save for another reason.
  - `seogo flush --stop` and `seogo setup --apply --answer-first off` could say that nothing waits while a write was just being accepted. They wait for it.
  - After an error the log of these writes is read again. For that moment another command could take it, and a write that was answered next could stay in the log unseen when the server then started without this setting; and
    `seogo flush` could say that all is saved. Now the server keeps the log, and `seogo flush` waits, or says that it is not known.
  - A command that read a list (`file_read`) in the moment the server saved it could show a new line twice. A write that waited in vain says how long it did, and gives up in its own time.
- **`seogo sync` starts fewer git commands** (about a fifth less): it asks only once where the repository is.
- `seogo doctor`, `export` and `pack export` say it when git cannot tell which memories it leaves out. They were silent.
- A session of `seogo serve --direct` hears that its rules changed also when nothing watches the files.
- The errors, the details of `seogo doctor` and the comments in the `seogo.toml` of a new folder use the words of 0.6.2: "personas" and "computer".

## 0.6.2 (2026-12-28)

Writes that are answered first hold on a slow disk and can be turned on with one command, a backup asks about memories that look private, an open room hears of changed rules, and a weekly look if you want one.
No format changes, and no new setting.

### Changes to make

- **On every upgrade:** `seogo update`, or the usual line of the installer ([README](README.md#quick-start)). Then let the rooms reconnect. A server that was started by hand is left alone; restart it yourself.
  `min_seogo` can stay as it is.
- **A backup that runs by a schedule:** add `--hidden-memories in` (as it was until now) or `out`, and `--pictures`, to its command. A question now ends with exit code 1, and nothing is made.
- **A script that looks for a sentence on the screen** has to look for the new one: "personas" and "computer" ([below](#everything-062)). JSON, commands and options stay.
- **Going back to 0.6.1:** turn off what you turned on, first `seogo setup --apply --answer-first off`, then `seogo setup --apply --weekly off`, and then run `seogo update --back` ([more](docs/compatibility.md#going-back-from-062-to-061)).

### <a id="everything-062"></a>Everything

- **For a computer whose disk is often slow: `seogo setup --apply --answer-first on`.** The server of this folder then answers a write when it is safe on this computer, and puts it into the files later. That has been there since 0.4.0, but only as a setting to be
  written by hand. Restart the server after it. `off` saves what waits and takes it back at once, without a restart. The default stays as it is ([more](docs/config.md#answering-first)).
- **A server whose folder could not be read for a moment while it saved a write did not answer that write, nor any after it, until it was restarted.** The write was in its file. This could happen since 0.4.0, on a slow disk most of all, with and without writes that are answered first.
- With writes that are answered first:
  - A command that read the folder while the server saved, or after it was killed in the middle, could see a new line of a list twice: `seogo check` then named a person as created twice, and a `seogo sync` at that moment pushed nothing. Each line is there once now.
  - A write to a sqlite memory store was refused after 5 seconds (`not_accepted`) while other writes were being saved to a slow disk. It is answered now.
  - A write to private memory is put before all others that wait, and waits up to 30 seconds instead of 5 (meanwhile saving is tried every few seconds, however long it did not work before), so that nobody has to send it again on a busy computer. Its text is still never in the log.
- **`seogo backup` asks before it takes memories that look private.** When a rule in `.gitignore` keeps some memories out of git and not the others, or names an owner, it says whose and how many, and asks: `--hidden-memories in` or `out`. A folder without such a rule sees nothing new.
  `seogo doctor` and `seogo export` say it too, and `seogo pack export` marks such facts about the world ([more](docs/config.md#backups)).
  **A backup that runs by a schedule:** a question, also the one about large pictures, now ends with exit code 1 instead of 0, because nothing was made. Add `--hidden-memories in` (as it was until now) or `out`, and `--pictures`, to its command.
- **An open room hears that its rules changed.** Until now it went on with the old ones until somebody asked it to read them again. The next answer of a seogo tool now says once that the rules or personas of the room are another text, and which call brings it
  (`room_changed`). Nothing is stored for it. It does not reach a conversation that calls no tool, or one from before a restart of the server ([more](docs/config.md#who-speaks)).
- **Once a week, what somebody should look at:** `seogo summary --days 7 --needs-look` says only that, in a few lines, and ends with 3 when there is nothing. It also counts memories that are out of date or there twice, and checks the folder itself when no server runs.
  `seogo setup --weekly on` lets a connected bot in Orca say it every Monday; in a week with nothing no agent is started. There is none unless you ask for it ([more](docs/clients/scheduling.md#once-a-week-what-somebody-should-look-at)).
- On Windows `seogo update` could refuse with "this runs inside a seogo server" although it did not: Windows gives the number of a process that ended to another one, and that was a server now and then. It also looks which of the two began first now.
- **The words on the screen are those of the README:** in English the AI personas are "personas" and no longer "people", and a PC is a "computer"; in Korean they have one word everywhere, too. This holds for `seogo summary`, `doctor --format text`, `setup`, `init`, the panel,
  `--help` and the installers. Commands, options, settings, JSON and the texts for agents stay as they are, and so do the folders you have. A script that looks for one of these sentences has to look for the new one.
- `seogo sync`, `commit` and all else that calls git wait less: that a short git command has ended was noticed up to 20 ms late, each time.

## 0.6.1 (2026-12-28)

Five things that came up when a new user did the first steps by chat only. No format changes, and no setting.

### Changes to make

- **On every upgrade:** `seogo update`, or the usual line of the installer ([README](README.md#quick-start)). Then let the rooms reconnect. A server that was started by hand is left alone; restart it yourself.
  `min_seogo` can stay as it is. Going back is `seogo update --back` ([more](docs/compatibility.md#going-back-from-061-to-060)).
- **A bot that is connected already:** after the update run `seogo setup`, then the command it names, and open a new chat. The section in the bot's instructions gets the new text; one that you edited stays, and the plan shows the
  difference. What is in the room card and in `workspace_guide` comes with the new server, in the next chat.
- **The rule `rules/world` of a folder that you have** stays as it is. The guide says the same. A bot that reads only the rule can still write a world at once; to rule that out,
  put "(In the first interview, and when the world is chosen or changed: only after the yes to a summary.)" in the place of the sentence in brackets about the first interview.

### Everything

- **"Make a side panel" leads to the panel of seogo.** The section of a bot says that there is one, and the new topic `workspace_guide(topic="panel")` (`seogo guide panel`) how: show the plan, ask, make it. You turn it on.
- **The first interview is not offered again in a folder that is set up.** When something is written about the world, or there is a second room, the room card leaves out the line that offers the interview, and `workspace_guide` does not suggest it.
  The card then says that the folder is set up. This holds for folders of earlier versions too; `ROOM.md` stays as it is. "Let's do the interview" works at any time and leaves out what is settled ([more](docs/config.md#persona)).
  In a new folder the offer does not call the place empty any more.
- **`seogo` works before Orca was restarted.** A program that ran during the installation does not know the new `PATH`. The section of a bot and `workspace_guide` now name the full path of `seogo` on this PC for that case, in the form that
  PowerShell, Git Bash and the shells of macOS and Linux take. It is written into no file of the folder. The installers say it at the end.
- **The room card says what may be written:** everything, memories only, or nothing. A bot whose own instructions say that it starts by reading no longer has to guess what the folder allows. Whether it asks first is still up to its instructions and the rules.
  Where rooms have a token, or the role may write only a part, the line is left out: it would not be right for everyone.
- **A summary first, also when a request is exact.** The guide says for a world, a new room and a new person: show all of it on one screen, mark what you did not say, and write after one yes. "Do it without asking" still does it at once, and
  facts you tell in a conversation are still written down without a question.

## 0.6.0 (2026-12-28)

People answer with their faces, a world with its people goes to others as one file, and a folder has a backup.
The formats of the workspace files stay as they are, and no setting has to change.

### Changes to make

**On every upgrade**

- `seogo update` (from 0.5.0), or the usual line of the installer ([README](README.md#quick-start)). Then let the rooms reconnect. A server that was started by hand is left alone; restart it yourself.
- `min_seogo` can stay as it is: there is no new setting, and 0.5.0 on another PC reads the same folder.

**When you use one of these**

- **Faces in a folder that you have:** nothing changes until you ask for them. Say in a chat "put the faces in", then run `seogo setup --apply` for a connected bot and open a new chat ([how](docs/config.md#faces-above-the-answers)).
- **Scripts:** `seogo init --starter yes` now makes three people, not one; for only Seorangi use `one`. `seogo setup` at a terminal answers in words; `--json` gives the JSON (without a terminal nothing changes).
  `seogo init` without `--lang` takes the language of the PC.

**What cannot be undone**

- A pack that you gave away. Look through the text that `seogo pack export` writes for you before you say yes.
- `workspace_undo` takes an import or a restore back for 7 days. Before you go back to 0.5.0, undo with 0.6.0 what you do not want to keep.
- Going back is `seogo update --back`. 0.5.0 cannot read a backup file: restore what you need first ([more](docs/compatibility.md#going-back-from-060-to-050)).

### Everything

- **New: packs.** A pack is a made-up world with its people and rooms, as a folder or a zip, to give to others. [docs/pack-format.md](docs/pack-format.md) says how to make one by hand,
  and [examples/pack](examples/pack) is one.
- **New: `seogo pack import <folder or zip>`** takes the people, the rooms and the world of a pack into a folder, or with `--into <new folder>` makes a new one; `seogo init <new folder> --pack <pack>` does the same, and the questions
  of `init` offer it after the five worlds. The first call only shows what would come in and gives a code; a yes in the chat is enough. Names that are taken are asked about, nobody is written over, and two worlds are not mixed. One
  `workspace_undo` takes all of it back ([how](docs/config.md#a-pack-of-somebody-else)).
- **New: `seogo pack export`** makes a pack out of your people, rooms and world. It shows everything first. Memories, rules and settings are never in it, pictures lose the place where they were taken, and nothing is made when a text repeats what is
  remembered about you ([how](docs/config.md#a-pack-for-others)).
- **New: `seogo backup` and `seogo restore`.** A backup is one file with the texts, pictures and memories of your folder, for you alone. It comes back as a new folder, or single people come back into the one you use. Private memories are left out and
  counted; `--private` puts them into a file of their own, which is not encrypted. A private memory that was deleted for good stays deleted on this PC ([how](docs/config.md#backups)).
- **New: a pack from GitHub.** `seogo pack import https://github.com/<owner>/<repository>/tree/<branch>/<folder>` takes the pack in a public repository.
- **New: `seogo guide pack`** (`workspace_guide(topic="pack")`): how an agent takes in a pack, makes one, and makes a backup.
- **New: `seogo pack check <folder or zip>`** looks through a pack before anybody uses it: hidden characters, secrets, programs, tricks in a zip, and lines that a person should read. It changes
  nothing. `--text <file>` writes everything that an AI would read into one file.
- **New: faces.** In an Orca chat a person answers with their small picture above the name label. New folders have it from the start; say "leave the faces out", for all rooms or for one, and it stops. A folder from before stays as it is until
  you ask for it, and a bot that is connected already gets the sentence it needs with the next `seogo setup --apply` ([how](docs/config.md#faces-above-the-answers)).
- **New: Bori and Dduktak.** A new folder has two more people beside Seorangi: a dog who tries things first and a beaver who measures before building, so a question to everyone gets three opinions. When nobody is called Seorangi answers as before.
  `seogo init --starter` takes `all` (proposed), `one` (only Seorangi) or `no`; **`yes` now means `all`**, so the next person of such a folder is number 0004. A folder from before gets them only when you ask (`seogo guide person`).
- **Changed:** `seogo init` asks in one language, makes the folder only after the last question, and says in words what it is going to do on the PC; so does `seogo setup` at a terminal. Without a
  terminal, and with the new `--json`, `seogo setup` answers in JSON as before. When `--lang` is left out, `seogo init` takes the language of this PC for a new folder, and `seogo setup`
  the one of the connection, then `SEOGO_LANG`, then the one the folder is written in.
- **Changed:** a new `AGENTS.md` has its values filled in, so `seogo doctor` no longer warns about blanks in a new folder. The first interview leaves out how people answer about
  personal details when that was chosen already.
- **Changed:** the [README](README.md#start-in-orca) begins by chat: one sentence to the bot, which installs seogo and asks what it needs.
- **Changed:** the side panel shows a large portrait as a square of 160 pixels, also one that is a webp.
- The worlds that `seogo init` offers are packs now. What they bring stays the same.
- **Changed:** a new file gets no name that Windows cannot have (with `< > " | ? *` in it, or `COM` or `LPT` with a small digit), also on Linux and macOS. What is there already is left alone.
- **Changed:** the guide says where other programs were tested, and no longer offers Bori and Dduktak where they are already.
- **Fixed:** a picture that is deleted for good (`resource_delete` with `purge`) leaves no small copy of it on this PC.
- **Fixed:** `seogo migrate --merge` no longer lists an entry under `deleted_elsewhere` ("still here") that was deleted for good in the target too and only had its file left.

## 0.5.0 (2026-12-27)

seogo upgrades itself with one command, keeps the photos and videos you give it, changes a name everywhere at once, and brings what your other PCs push by itself.
The formats of the workspace files stay as they are, and no setting has to change.

### Changes to make

**On every upgrade**

- Run the usual line of the installer ([README](README.md#quick-start)): it finds 0.4.0 or 0.3.x, shows a plan, asks, replaces the program and restarts the servers. From 0.5.0 on
  `seogo update` does the same. Then let the rooms reconnect: new tools and arguments are seen only then. A server that was started by hand is left alone; restart it yourself.
- An installer that runs without a terminal now installs nothing over an older seogo and ends with an error. In a script use `-ProgramOnly` (Windows) or `--program-only`.
- `min_seogo` can stay as it is: no new setting needs it. For [private memory](docs/config.md#private-memory) upgrade every PC first.

**When you use one of these**

- `seogo sync`, also in a daily job, puts commits together in a copy and no longer runs `git rebase` in the folder ([more](docs/compatibility.md#upgrading-from-040-to-050)):
  - **A folder with a sparse checkout (`skip-worktree`) cannot be synced any more** when the remote has something new: check it out completely, or `git pull --rebase` by hand.
  - It leaves symbolic links, submodules and names that differ only in capitals to `git pull --rebase`, and needs free space on this PC for a copy of all files that git has, plus 500 MB.
- `autostart = true` in `.seogo/setup.toml` on Linux or macOS: the next `seogo setup --apply` also makes a service of your user that starts the server at every login. The plan shows it first.
- Scripts: `seogo setup --open-chat` alone does only that and no longer the rest of the setup; `seogo search --type` with a type that there is not ends with exit code 1; some errors have
  another code than before (a wrong argument is `invalid_argument`, not `permission_denied`).
- `node_query` and `resource_get` still answer, with a `deprecated` note. They go away in a later version: use `node_get`.

**What cannot be undone**

- **A changed name (`node_rename`) cannot be undone with 0.4.0.** Undo it with 0.5.0, within the days that `workspace_undo` keeps, before you go back. Upgrade every PC before you change a name.
- `memory_forget` with `purge = true` deletes a private memory for good.
- Going back to 0.4.0 is `seogo update --back`. The folders stay as they are; what 0.4.0 does not know then: [compatibility.md](docs/compatibility.md#going-back-from-050-to-040).

### In short

1. **`seogo update`**: a newer version with one command, and `--back` for the one before.
2. **Photos and videos**: "keep this photo" in one call, with a smaller copy, a name and a description. Videos have a length, a size and a preview.
3. **Another name** for a person or a room, everywhere at once: fields, folders, photos, texts, memories, and the open chats.
4. **Private memory** stays on this PC and never goes into git.
5. **Other PCs**: what they push comes by itself when you turn it on (off by default), and a sync that is ended in the middle leaves no half changed folder.
6. **Who speaks**: several people answer one message, "call Sora" calls Sora, and a former name still finds the person.
7. **An easier beginning**: `seogo init` does the whole setup, the server starts at login on Linux too, and `seogo doctor` says in plain words what is wrong and puts it right with `--fix`.
8. **In Orca**: the people of a room beside its chat, a chat for every room, and a picture for a new bot.

### Added

- **The people of a folder beside the chats, in Orca's right sidebar.** Choose a room and click a face: that person is called in the chat of the room, which comes to the front. `seogo setup`
  asks once what the panel is to be called; a person turns it on in Orca. Nothing is sent when it is not certain whom or where. [orca.md](docs/clients/orca.md#the-people-beside-the-chats).
- **A new bot can have the face of its first person.** While it still has one of Orca's drawings, `seogo init` and `seogo setup --apply` offer it once: seogo opens the bot's chat, says what to
  select and shows the path of the picture. `seogo panel bot-picture` does it later. seogo changes no file of Orca. [orca.md](docs/clients/orca.md#connect).
- "Call Sora", and the same in Korean, calls Sora: whoever is asked for like that speaks. Before, it was only a guess, and whoever leads the room answered.
- **Another name for a person or a room, everywhere at once** (`node_rename`, `seogo rename`): the fields, the folder and the photos in it, the texts, the registry and the memories. It shows
  every place first and asks about the ones that may mean somebody else. All of it is done or nothing, also when it is ended in the middle, and `workspace_undo` takes it back. A whole name that is one word ("Home")
  is asked about where it may be just that word. Other PCs move the photos that git does not have by themselves, by a list of the old and new paths, and never over another file. [config.md](docs/config.md#changing-a-name).
- **Open chats hear of a changed name.** `next` in the answer of `node_rename` is a command that tells the open chats of its rooms to prepare the room again; the yes to the new name counts
  for that too. `seogo summary` names what is left, also on the other PCs. [config.md](docs/config.md#changing-a-name).
- **"Keep this photo" in one call.** `resource_register` with `source` makes a smaller copy (webp) of a photo, also of one from the chat, gives it a name and a folder, registers it and writes down
  what it shows. The place where it was taken and the camera are left out, a damaged picture is refused, and the same photo is not kept twice. When it is registered but its file is not on this PC, it goes back to its place, or the answer says that it is not kept; so it does when another file lies at that place, and `resource_update` with `replace_with` keeps the photo in the place of that one. The original stays where it is. Up to 20 at once
  (`pictures`). It needs a `store` in the kind. [config.md](docs/config.md#keeping-a-photo).
- **Videos.** A folder of videos is registered as videos (`media="video"`; before, only the pictures in it got in), with their length and size (mp4, m4v, mov, webm; `where` takes `media.seconds`), a description that is
  checked like that of a picture, and `preview`, a small picture that others made of the file. The preview goes along when a name changes and stays out of git with its video. "Keep this video" copies one in one call.
  [config.md](docs/config.md#videos).
- The hook `on_change` gets the number, kind and path of newly registered files.
- **People are found by a former name**, with a note who it is now. A message that calls somebody by the old name reaches them.
- **Several people answer one message.** "Sora, Ben, Seorangi. What do you think?" calls all three; before, the last name was missed. In a new
  folder a question to everyone ("What does everyone think?", "What do you guys think?") brings everyone in the room, and three people in a room of more than five. A task ("translate all comments") is still done by one. Rooms you have stay as they are; one line in the
  room's document turns it on. [config.md](docs/config.md#who-speaks).
- **A new room with its chat after one question, and all chats of a new PC at once.** On a PC with a connected agent program the answer of `node_create` holds
  the command that opens the chat of the new room, with a code for this one chat. `seogo setup --open-chats` opens a chat for every room that has none.
  `seogo setup --open-chat` alone now does only that, not the other steps of the setup. Two commands at once do not open a chat twice.
- **`seogo doctor` in plain words, and `seogo doctor --fix`.** `--format text` says in sentences what is wrong, in English or Korean. `--fix` shows what seogo can put
  right by itself, asks, and does it: commit what has waited for a day, its lines in the git files, missing tokens, waiting memory, the start at login, a server that is off. It deletes nothing and
  does not push. For agents: `--fix --plan <code>` after a yes. `seogo summary` says what a check finds and how much can be fixed;
  what is about private memory it only counts.
  [config.md](docs/config.md#seogo-doctor-in-plain-words-and-what-it-can-fix).
- **Private memory: what stays on this PC.** The memories of an owner with `memory = "private"` in `seogo.toml` never go into a commit, a commit message, a push, a
  normal export or the committed copy of a database. Two ignore rules keep them out of `git add -A` and of an older seogo too. Lists, searches, bundles, `workspace_undo`
  and `seogo memory review` leave the texts out unless the call names the owner. `memory_forget` with `purge=true` deletes one for good after a confirmation, with
  its older texts. `seogo mirror --private yes` allows a copy in the mirror, `seogo export --private-only` makes one by hand. A new folder has the place
  for it (`user-private`), and `seogo init` and the first interview ask whether to use it (topic `private` of `workspace_guide`). The files are not
  encrypted, and every room can read them. An owner whose memories are in git can become private later: `seogo sync` keeps the files on every PC when the commit
  takes them out of git. [config.md](docs/config.md#private-memory).
- **`seogo update`: a newer version with one command.** It gets the release, compares its checksum and (with `gh`) who built it before it runs it, reads the
  folder of every server on this PC with it, shows the plan and asks. Then it replaces the program and restarts the servers one at a time: answered writes are
  saved, no write is cut off, and a server counts as started when it answers with the new version. When one does not start, all go back. The work goes on when the
  window is closed or the command is ended with all it started, and a run that was cut off goes on when it is called again. One that hangs is said after two minutes, with how to end it and go on. `--back`, `--to`, `--from`, and `--plan <code>` for agents.
  Servers started by hand and stdio servers are named and left alone. A server that was told to end is never left off without a word: it is waited for and
  started again, and one that does not answer at the end is named with the command that starts it. The plan says whether it was checked who built the program. On macOS it replaces the program and says how to restart. [README](README.md#quick-start).
  An installed file that another program has open for a moment is waited for, and nothing is put over one that stays unreadable. When the plan is not the same any more, it says what is different.
- **The installers take over from an installed seogo** with `seogo update`, so also 0.4.0 and 0.3.x are upgraded by the usual line. Without a terminal they install
  nothing, print the plan and end with an error; a script that only wants the files uses `-ProgramOnly` or `--program-only`. They check the attestation when `gh` is logged in, and refuse to put an older version
  over a newer one (`-Older` and `--older` do it).
- **A server that does not start says why.** `seogo serve --http` keeps `<key>.start.json` next to its lock in the state folder: whether it still reads the
  folder, serves, or why it ended. `seogo setup --apply`, `seogo status` (`starting`, `last_start`) and `seogo doctor` (`server start`) read it, so a slow start
  is no longer taken for a failed one. A second server of a folder ends at once, also while the first one still reads;
  one that follows a server that has ended waits until the lock of that one is free.
- **`seogo setup --apply` starts the server on Linux and macOS too, now and at every login** (when `autostart` is on): a systemd unit or a launch agent of
  your user. The plan shows the file and the commands first, and a file that is there is kept. The macOS part is **not tested**.
  [config.md](docs/config.md#the-server-at-login).
- **The section that `seogo setup --connect` writes for a bot says three more things.** What the owner decides or asks to remember goes into the folder and not into
  the memory files of the bot; a chat that has gone on without a person is put right with the next answer; and a long text is read to its end. A section
  that nobody edited gets the new text with the next `seogo setup --apply`. In a folder without private memory the bot does not write down what is private, and asks
  first whether to make a place for it.
- **`seogo init my-team` does the whole beginning.** It makes the folder, asks its questions, checks the folder, and in a terminal goes on with this PC as
  `seogo setup --apply` does: it asks for the bot, shows the plan, and carries it out after a yes. In a folder that is a workspace already (a clone) it asks
  only about this PC, and offers the usual `.seogo/setup.toml` when there is none. Without a terminal it does nothing on the PC and prints the next command.
  - Orca without a bot is no longer passed over: seogo says how to make one and looks again.
  - The proposed port is the next free one when 47821 is used on this PC.
  - The installers: seogo works in the same window at once (Windows), or after one line to paste (macOS, Linux).
- **What your other PCs push comes by itself.** `seogo setup --apply --receive 30`: every 30 minutes the server of the folder looks at the remote and puts what is new into the
  folder, also rules and settings, without a question. Off by default, and it never pushes. Commits and changes of a person are not touched: then nothing comes, and `seogo doctor` and the summary say why.
  `seogo sync --receive` does it once. [config.md](docs/config.md#receiving-from-other-pcs).
- `.seogo/local/` has a `.gitignore` of its own, so git leaves it out also where the rule of the workspace is missing.
- **Which seogo do the other PCs have?** `seogo sync` writes a small file for this PC, `.seogo/pcs/<number>.toml` (a random number, the version, the day, and
  a name if you gave one), when the version changed and it sends other commits anyway. `seogo doctor` lists the `other PCs` and warns about one that is
  older than `min_seogo`. `seogo setup --pc-name` gives the name. To have none of it, let git ignore `.seogo/pcs/`. [config.md](docs/config.md#other-pcs).
- `seogo setup` looks whether another program has the port before it registers anything, and names the folder when it is another seogo server.

### Changed

- `max_bytes` in `[resources]` is only about files that are copied. One that is registered where it lies may have any size. A big copy no longer goes through memory: 200 MB were refused before, whatever the limit.
- **`seogo commit` stops when the list of registered files is broken or gone** and a kind has `local_only = true`: a photo that is to stay out of git could get in.
  [config.md](docs/config.md#resources).
- **A person without a style document no longer stops the room.** With `require_docs = true` only the first of `docs` is needed: without it nobody knows who
  that is, and the bundle fails as before. Another one that is missing, also one of `docs_on_demand`, is named where that person speaks, and `seogo check`
  warns. A PC with 0.4.0 or older still refuses such a room.

### Fixed

- **The HTTP server ends within seconds after it has saved.** An MCP client keeps a stream open for as long as it runs, and a server that was asked to end
  (`systemctl --user stop`, Ctrl+C) waited for it without a limit. Now it saves what it answered, gives calls that run 3 seconds, and ends.
- The unit that `seogo service install` prints keeps a `$` in a path, and has the folder settings of the terminal. The launch agent is started again only
  after a failure.
- `install.ps1` leaves entries such as `%USERPROFILE%\bin` in the PATH of the user as they are written.
- `min_seogo` of a new folder is the oldest version that can read it, not the one that made it.
- **A file that somebody takes out of git is no longer deleted by `seogo sync`**, neither on that PC nor on the others, when a `.gitignore` leaves it out or it is registered with `local_only = true`. The
  answer names such files (`left`). `git pull` still deletes them.
- **A `seogo sync` that is ended in the middle leaves no half changed folder.** It puts the commits together and checks them in a copy, then renames the files into place; the next write, sync
  or start of the server does what is left. There is no moment without a `seogo.toml` any more, others can write while it copies and checks, and a file that somebody saves at the last moment stays theirs. Where somebody writes every few seconds it lets
  them wait the third time, so it ends.
- **`seogo sync` does not bring back what was taken out of the remote.** Commits of this folder that a push with force removed there stopped nothing: they went on top of the new ones and were pushed again. Now a person decides, and the message has the commands.
- When another git held the index just as `seogo sync` committed a file of its own, that file looked changed and the next sync pulled nothing. Sync now
  says so, and the next one puts it right.
- `seogo summary` and `seogo commit` are faster on a slow disk: to learn which registered files stay out of git they read only the registry, not every page and memory.
- A big file is read before the write when it is registered by its path, so it no longer fails after five seconds while others write.
- An answer after an error says when its `request_id` could not be made free again; the next try with it was refused without a reason.
- `node_related` with a relation that goes the other way, or that there is not, said only that there are none. Now `hint` has the call to make, or the names there are.
- A search in a type that there is not (`node_search`) names the types there are; it answered that nothing was found. `seogo search --type` with such a type ends with an error (exit code 1) too; it ended with 0.
- The code of an error goes by how its text begins: a wrong argument was `permission_denied`, and a conflict, a failed check or a search without a result had the code of a word in a file name, a title or a value.
- A list of private memories deleted for good that was damaged, or open in another program for a moment, counted as empty: `seogo mirror`, an import or the next deletion could forget or bring back what was deleted.
- `seogo migrate` to another store takes along which private memories were deleted for good; an old copy could bring them back there.
  With `--merge` one that is alive in the target stays there and is named in `deleted_elsewhere`.
- After a server with SQLite memory was ended, a line of its pending file that could not be read took the ones behind it along. All others are written now; that line is kept in `.locks/<db>.damaged.jsonl`, and `seogo doctor` says so.
- A write right after a change of `seogo.toml` read the files with the settings from before it.
- `seogo setup --connect` without a running server left a bot whose tools were refused. Now it says to start the server first, and opens no chat before the tools are there.
- A chat that another bot opened, with the name of that bot before the name of the room, was taken for a chat of no room.
- A full disk is said as that. The hint was to look for another name.
- `purge` of a copy over 64 MiB is refused at once, with what to do instead. It took three times its size in memory and failed.
- The documented `gh attestation verify` had a `--repo` that current versions of `gh` refuse.

## 0.4.0 (2026-12-25)

An agent answers as the people of your workspace, and seogo keeps their pictures. A write can be undone, files can be read by path, and
writes can be answered before they are in the files (off by default). The formats of the workspace files stay as they are.

### Changes to make

**On every upgrade**

- Install, then restart each server when no write is running, and let the rooms reconnect: new tools and arguments are seen only then. Step by
  step: [release-checklist.md](docs/release-checklist.md#2-replace-the-version-on-a-pc).
- **Upgrade every PC of a shared workspace before you add new settings.** 0.3.1 and earlier read nothing in a workspace whose `seogo.toml` has
  one. Raise `min_seogo` to `0.4.0` in the same commit. All of them: [compatibility.md](docs/compatibility.md#mixed-versions).
- Going back to 0.3.1 has an order: [compatibility.md](docs/compatibility.md#going-back-from-040-to-031).

**When the workspace has people** (members of a bundle that own memories)

- **Agents are told to answer as one of them, without a setting.** To turn it off: `enabled = false` in `[persona]`. `seogo doctor` names the types
  it took for people. See [config.md](docs/config.md#persona).
- **The text of their bundles changes:** a card and one line about each person, not everybody's texts. To keep the text as it was, byte for byte:
  `layout = "plain"` in the bundle; to have everybody's texts under the card: `people = "full"` in the case. See
  [config.md](docs/config.md#the-card-of-a-room).

**When you register files** (`[resources]`)

- **`local_only` of a kind had no effect before; now it decides what `seogo commit` takes.** With `true` it leaves out files that git does not have
  yet. With `false` written there it also takes files that are only registered where they are. Without the line nothing changes. Look at your kinds once.
- `node_get` gives the number of a node's files for each kind (`resources`) and no longer their ids under `relations`. Where the ids are needed, call
  `resource_list` with `id`.
- `node_search` without `type` no longer lists registered files; it says how many match. To find them, give `type`, or use `resource_list` with `text`.
- To have agents speak of pictures by their descriptions, a folder you have needs a rule: ask for the guide of pictures (`workspace_guide`, topic
  `photos`), which offers to add it. seogo does not change your rules.

**When you use one of these**

- `node_query` and `resource_get` are not listed any more. They still answer, with a `deprecated` note, until 0.5.0 at least. Use `node_get`: `type`
  with `filter`, or the `id` of a resource (its fields are under `fields`, and `exists` is `present`). Without `limit` it gives 50 nodes, `node_query` 100;
  `next` says where to go on.
- A script that takes an empty answer of `memory_search` to mean "not known" should look at `similar` too.
- A script that pipes answers into `seogo init`: use its options (`--preset` and others). There are new questions, and an unknown layout or memory backend is now an error.
- A script that runs `seogo sync` with a mirror: it now ends with exit code 1 when the mirror is not complete, although `ok` stays `true` for
  the commits and the push. Look at `mirror.error` or `warnings`.
- `[schedule] runner = "os"` on Windows: run `seogo setup --apply` once on each PC. The name of the task now ends with a hash of the path, because two
  workspaces in folders of the same name shared one. The task you have is not made twice; until then `seogo doctor` says `schedule` is not confirmed.
- `[wiki] index` names a page that you wrote: seogo leaves it alone now. When seogo should keep the list, move your text to another page and delete the file.
- A wiki that two PCs write: the first `seogo sync` adds a block to `.gitattributes`. 0.3.1 merges by it too, but does not put the files right.

### Agents answer as the people of the workspace

- The server instructions start with a rule: answer every message as a person of the room, and prepare the room with `context_bundle` first.
  `workspace_ping`, `workspace_check` and `workspace_types` say the same under `prepare`. `[persona]` can name other types or replace the rule.
- **A room is prepared with a card:** who speaks, what to call next, how to write the name labels, then the room's document, the rules, and one line about
  each person (label, id, `role`, `language`, `voice`). The texts of a person come with `ids`, before the agent writes as that person. A room with more
  than 12 people shows only those who lead it (`lead_where`). Before, a large room took several parts, and its own document could be missing from the first.
- **seogo finds who speaks:** `context_bundle` takes the message as `for`, and the texts of the person it calls come with the room in one call. When it
  calls nobody, `pick_random` of the case picks somebody, else those who lead speak. A name that may be an ordinary word is only suggested. `pick`
  takes some members at random, and `have` leaves out what the conversation has already. `seogo bundle` has `--for`, `--pick` and `--have`. See
  [config.md](docs/config.md#who-speaks).
- `lead_from` and `rules_from` name a field of the room, so that each room says itself who leads it and which rules it follows. See
  [config.md](docs/config.md#what-a-room-says-itself).
- `recent_memories` can be set for a case, with tags of memories that are always shown (`memories_always`) or only counted (`memories_on_demand`).
- `<!-- seogo:omit begin -->` and `<!-- seogo:omit end -->` leave a stretch of the room's document out of the answer, e.g. a list of everybody. A file of
  `pick_docs` over 8,000 bytes is left out too. The card names both and says how to read them.
- **A keeper of the workspace:** `[persona] keeper` names the person who answers questions about the workspace and changes it for the user. The new
  tool `workspace_keeper` hands the job over. It is the only tool that writes `seogo.toml`, and only this value; it needs a role with the new
  group `workspace`. See [config.md](docs/config.md#the-keeper).
- **A shared world:** [config.md](docs/config.md#a-world) shows how the people share a background, a company or a village you made up, and who the user is there.
- `seogo check` and `seogo doctor` warn about long texts of people (`warn_member_bytes`), about server instructions that are longer than some clients
  show, and about names in a room that are not there. A closed room is not in the `rooms` of `workspace_types` any more.

### Pictures of people

- **The registry of files can be the list of photos.** A kind in `[[resources.kinds]]` can have `fields` (e.g. the scene); `resource_list` finds files by them (`where`) or
  takes some at random (`pick`), from those who are here now. Owners take turns, and the last 60 picks do not come again while others match. See
  [config.md](docs/config.md#resources).
- **A picture has a description that agents write when they first look at it**, with the day and who looked (`checked`, `checked_by`). After that they speak
  from it and do not open the picture again. `resource_list` says which pictures have none or changed since (`describe`) and what to do (`next`).
  `resource_update` has `add`, `checked` and `expect_sha`, so a checked description is not written over unread; `history = true` shows the ones before.
- **Pictures are found by words** (`text` in `resource_list`), also on a PC that has the registry but not the photos.
- `resource_register` takes a folder, a pattern or a `catalog`: up to 500 files in one write, with the descriptions of the catalog. `resource_update` takes `ids`
  for the same change of many files.
- `single = true` for a kind of which a person has one, e.g. the portrait: a new one archives the one before. `status = "active"` brings an archived file back.
- `resource_list` also reads lists that something else keeps, e.g. an index of photos (`[[resources.catalogs]]`).
- `workspace_guide` and `seogo guide` have the topic `photos`: what is there and what is missing, then one question at a time. It goes on where it stopped, and
  says what to add when `seogo.toml` has no place for pictures. `use` of a kind says what the guide uses it for.

### Photos in git or not

- **With `local_only = false`, `seogo commit` takes registered files that seogo did not write itself**: as they were registered and nothing that lies next to them, in
  commits of their own. `registered` in its answer says how many, how big and the first names.
- It leaves out, and says why: files of a kind with `local_only = true` that git does not have yet, what somebody is taking out of git
  (`git rm --cached`), and registered files with the name of one that holds secrets (`.env`, `*.key`) that git does not have yet.
- When git does something else than `local_only` says, `resource_register` (`git`) and `seogo check` say which files and which rule is missing.
- `seogo mirror`, and with it `seogo sync`, no longer reads every file on both sides each time; `seogo mirror --compare` does. One file that it cannot read
  no longer stops it: it is named in `left`, and the next run tries it again.

### Undo a write

- New tool `workspace_undo`: give it the `request_id` in the answer of a write, and a new write puts back what was there before. When somebody changed the same
  thing since, it is refused and nothing changes. Without `id` it lists the last writes of the room. For 7 days, on the PC that made the write.
  See [write-guarantees.md](docs/write-guarantees.md#undoing-a-write).
- For that seogo keeps the old texts of its writes on this PC, outside the workspace: at most 7 days and 64 MiB. An answer has `undo_note` when its
  write cannot be undone (a purge, a file that is no text or too big, a text that looks like a secret).
- The answer of every write has a `request_id`, also when the caller gave none. Such a number is for the undo only: as the `request_id` of a request it is refused.

### Writes can be answered before they are in the files (off by default)

- `[accept] mode = "async"` in the local config: the HTTP server answers writes when they are in a log on disk, and puts them into the files after 10 minutes
  without a call, at the latest after 30 minutes. Reads see them at once. A killed server loses none and saves none twice. Big files, files that are no text,
  purges and a change of the keeper are answered when they are saved. See [write-guarantees.md](docs/write-guarantees.md#writes-that-are-answered-first).
- `seogo flush` and the tool `workspace_flush` save what waits now. `seogo commit`, `seogo sync` and every command that writes do so by themselves; what cannot
  be saved makes `commit` and `sync` end with exit code 1. `seogo migrate` and `seogo export` stop and name `seogo flush` while something waits.
- When someone else changed a wiki page meanwhile, changes of different lines are put together. For the same lines their file stays, and seogo's text is
  kept aside until the new tool `write_resolve` settles it. `[hooks] on_conflict` in the local config can tell somebody.
- A file that another program has open delays only its own writes. `/health`, `seogo doctor` and `seogo summary` say what waits and why.

### Files by path

- New tools `file_find` (file names by pattern, or every line with a text) and `file_read` (some lines, one section or the headings, up to 20 files in
  one call). They are listed only when `[files] roots` in `seogo.toml` opens folders; by default none is open. See [config.md](docs/config.md#files).

### Setting up in a conversation

- **New tool `workspace_guide` and command `seogo guide`:** the steps an agent follows to set the workspace up together with the user, one question at a time.
  They change nothing themselves. In English or Korean (`lang`, `--lang`, `SEOGO_LANG`).
- **`seogo init` puts a first person** (Seorangi, a librarian cat), a first room, a few rules and a world into a folder that has no people, in English or
  Korean, when you want them. In the first conversation the keeper offers a short interview: at most six questions, a summary, and it writes after your yes.
  `seogo init` also asks what people do when they are asked something about themselves that is not written down.
- `seogo init` also writes `.seogo/setup.toml`, so that `seogo setup --apply` works right after it. It writes the time zone of the PC, asks again
  after a wrong answer, and takes back what it wrote when a step fails. Its questions can be answered with options.
- `seogo setup --apply` starts the server when `autostart` is on and none runs (Windows). `seogo setup` gives its plan a code, and `--apply --plan <code>` carries
  out exactly that plan, for an agent that shows it in a chat first.
- **Connect a bot:** `seogo setup --connect "orca=<bot>"` gives an Orca bot the tools of the workspace and a section in its instructions; `--connect none` takes it back.
  `--nightly commit` (or `push`) makes a daily job of the bot, and `--open-chat <room>` opens a chat with the name of the room. `push` also sends commits that
  people made. See [config.md](docs/config.md#connections).

### Memory

- **When no entry holds every word as written, `memory_search` looks for similar ones**: other Korean particles and verb endings, other spacing, most words of a
  question, and loan words in Hangul or Latin letters. Of 116 made-up Korean questions it finds 109 instead of 56. Such an answer has `similar: true` and
  `note`. A search that found something before gives the same answer as before. One without an exact match takes about 0.1 seconds with 10,000 entries.
- `seogo check` and `seogo doctor` warn about active memories whose owner is not there any more, and say how to get them back. Before, they were missing
  from every bundle and nothing said so.

### The day after

- New command `seogo summary`: what each room wrote in the last 24 hours, commits, files left out and why, failed and slow writes, and whether everything
  is pushed. It begins with what someone should look at, in English or Korean, or as JSON. See
  [scheduling.md](docs/clients/scheduling.md#what-a-person-reads-the-next-day-seogo-summary).
- `seogo commit` and `seogo sync` note on this PC how each run ended. Before, the next commit that worked removed the only note of a failure. See
  [server-outage.md](docs/server-outage.md#the-runs-of-commit-and-sync).
- `seogo sync` says under `push_plan` what a push would send where, with a code; `seogo sync --push --plan <code>` pushes exactly that.
- **Two PCs that both write wiki pages can share them with `seogo sync`** without a conflict in the wiki log and index: git keeps the lines of both, and sync puts
  right what a merge by lines gets wrong, in a commit of its own (`wiki_commit`).
- A new line in the wiki log has the time and the name of who wrote. The time follows `settings.utc_offset_hours`, which is 0 (UTC) unless you set it.

### Other

- `node_create`, `node_update` and `node_restore` take a list for a field with `list = true` in `[types.sources.write.fields]`, e.g. the rooms of a person. See
  [config.md](docs/config.md#typessources).
- `seogo check` and `seogo doctor` warn about a rule with an anchor (`{#id}`) that no bundle has. `not_in_bundles` of the source names those left out on purpose.
- Changes made outside seogo are loaded faster: a server looks only at the paths the file watcher reported. Everything is still checked every
  `full_check_minutes`. See [config.md](docs/config.md#background-work-and-the-file-watcher).
- Files take less memory: the texts of wiki pages are read when they are asked for and dropped after 10 minutes without use. The first search after
  such a pause takes longer.
- `memory_add` to an owner with many entries is faster: files that did not change are not read again to find a duplicate.
- On Linux and macOS a write of many files flushes each folder once and not once for each file (counted on Linux; nothing was measured or tested on macOS).
- The message of `seogo commit` names the first five things a write changed and the number of the others. The audit log has them all.
- The call log has the time a write spent flushing files to disk (`disk.sync`), and what an apply looked at (`checked`, `paths_looked_at`).
- The `AGENTS.md` template says when to use the seogo tools and when your own file tools. The description of `request_id` in every write tool is shorter.

### Fixed: entries and texts that could be lost

- `seogo migrate` and `seogo export` left out memories that a server had answered but not yet written to its sqlite file when it was ended, and said
  `"verified": true`. Now they are written first, and nothing is changed when they cannot be read. A sqlite target replaced with `--force` no
  longer gets such old entries back at the next start.
- With a sqlite memory store, a change that was answered while the memory was being written to the database file could be lost when the server was killed right then.
- The first write to the wiki replaced a page at `[wiki] index` that a person had written. Now seogo changes only an index that it made or an empty one.
- `seogo init` emptied a `.gitignore` that is not UTF-8. Now it only adds its lines, and stops at one in UTF-16.
- Two files (or folders) of one source whose names give the same id became one node, and one hid the other without a word. `seogo check`, `seogo doctor`
  and `node_get` now name both places.

### Fixed: reads and writes

- **One missing file stopped every read.** When `seogo.toml` named a file that was not there (yet), or was being changed itself, each read was refused as
  `invalid_argument`. Now reads go on with what was loaded before and say so (`snapshot_stale`, `snapshot_error`), and writes are refused with the code
  `unreadable`, which says which file is missing and where it is named. A file that another program holds is tried again until it is free, after 3
  seconds and then less often.
- `absolute_path` in `resource_list` and `resource_get` began with `//?/` on Windows, which not every program opens.
- When another program had a file open at the moment a server read its own latest writes again, the server took the file for deleted and showed the
  workspace without it until the next check.
- A write or read that came while `seogo sync` put files away for a moment could fail with "cannot find the file" of a page it had nothing to do with.
- On Linux, a lock seogo let go could live on for a moment when seogo started a program (git, a hook) at the same time: the next write waited for
  nobody, and `seogo migrate` could say that a store is in use when no server ran.
- A request that was sent again with its `request_id` and could not start within 5 seconds was told that it "will not be written later", also when nobody had
  looked yet whether the first try counts.
- When seogo was killed while it wrote a new file, the unfinished `.seogo-tmp-...` file stayed in the workspace. The next write or server start now removes it.

### Fixed: commit and sync

- `seogo commit` reads the files it commits and no longer every file of the repository. In a repository with many or large files on a busy hard disk
  that took longer than the 300 seconds a git command may run, so nothing was committed.
- A running server did not notice that `[commit.schedule]` was turned on until its next start, while `seogo doctor` said that it commits daily. It now notices within a minute.
- A file with both kinds of line end (LF and CRLF, as `core.autocrlf = true` on Windows leaves a log) was left out of every commit. seogo now keeps the line ends a
  file has, and commits a file that has both. What an older version left out is taken once the file is committed by hand.
- With `core.autocrlf = true`, a wiki index written with other line ends stopped `seogo sync` with "uncommitted changes that seogo did not write".
- On Windows, a git that seogo had only half started when seogo itself was ended stayed for ever, and a program that reads the output of seogo to its end waited
  for ever. On Linux and macOS, a rebase now finishes when `seogo sync` itself is ended, as on Windows.
- A git hook that leaves a process running, with its output open, no longer holds `seogo commit` until that process ends.
- `seogo sync` says what to do when git was ended in the middle of a rebase and left its lock. `seogo sync --push` no longer stops for a page that was made again
  with its old name just before.

### Fixed: setup

- `seogo setup --apply` showed the server token when a client or schedule command that failed printed its arguments. The server token and the room tokens are masked now.
- `seogo setup --apply` changed line ends outside its own sections of `AGENTS.md` when the file had both CRLF and LF, and a section that a person had edited could be
  taken for seogo's own later. Now only the sections it adds or replaces change, and only when their text is one that seogo shipped.
- The text of a `pick` bundle said to call again with `people=[...]`, which the `context_bundle` tool refuses. It now names `ids=[...]`.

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
