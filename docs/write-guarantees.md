# What a seogo write guarantees

This page says what seogo promises when a write tool changes files, and what it
does not promise.

## One write = one transaction

A write tool (create, update, end, wiki page, resource and so on) first plans
every file it will change, on the workspace state the server has in memory. It
does not wait for a reload of the workspace. Then it applies the plan:

1. Read the files it is about to change (and the event logs and the resource
   registry, when it uses them). If one differs from the state in memory,
   because someone edited it or another write came first, bring that state up
   to date with those files and plan again. Old content never replaces an
   outside change this way.
2. Become the [writer](#one-writer-at-a-time) of the workspace
   (`.seogo/local/write.lock`), once no other program has
   [one of the files open](#files-that-another-program-has-open), finish any
   transaction that an earlier crash left behind (see below), and compare the
   files once more. A file that changed again stops the write with a
   `conflict`; for the wiki log and index, and for event logs, the write is
   planned again instead.
3. Check the result in memory, before anything is written: the workspace with
   the new contents must load, and every line of an event log or the resource
   registry that could be applied before must still be applied. If not, the
   write is refused with `check_failed` and nothing was written. Relation and
   bundle checks are not part of this step: a write can succeed and leave a
   `seogo check` error (for example a new persona that no room lists yet); run
   `workspace_check` or `seogo check` after a batch of writes. From here on the
   write is accepted (see [the time limit](#at-most-5-seconds-until-a-write-starts)).
4. Compare the files again, then write a journal to `.seogo/local/txn/<id>/journal.json`. Stage each new
   content as a temporary file next to its target, flushed to disk. Copy each
   old content into the journal folder as a backup. If another program has opened one of the
   files since step 2, wait up to 2 seconds for it;
   if it stays open, stop: nothing was written.
5. Add the audit entry. If the audit log cannot be written, stop and write
   nothing.
6. Mark the journal `committing`. Replace each file with one atomic rename,
   or remove it. Right before that, compare this file once more: if someone changed it since step 4,
   every file is put back and the write ends with the same `conflict` as in step 2.
7. Mark the journal `committed` (one atomic rename). This is the commit
   point: if it cannot be recorded, every file is rolled back and the write
   fails. Then the journal folder is deleted; if that fails, the write still
   succeeded, the result says so in `note`, and the next write deletes the
   folder without touching the files.
8. Put the checked result in place as the state reads answer from, then
   answer. The next read sees the write. A server reads the files again later,
   in the background and without holding the lock.

## One writer at a time

One lock per workspace, `.seogo/local/write.lock`, decides which process may
write. Every way to change the workspace takes it first: the tools of an HTTP or
stdio server, `seogo call` and `seogo memory add` when they write themselves, the
queue (`seogo memory pending --apply` and a server start), `seogo memory
upgrade`, `seogo import`, `seogo commit`, `seogo sync`, `seogo mirror` and the git
files step of `seogo setup --apply`. It is held for one write, or for one
command; threads of one process take turns the same way.

- **Waiting is limited.** A write tool waits within its 5 seconds
  (`not_accepted`), `seogo memory add` for `--lock-wait` seconds (then it
  queues the entry), other commands for 30 seconds. The error says that nothing was
  written and which process has the lock (`held by the HTTP server (pid ...)`).
  `seogo sync` takes the lock after its local commit, gives it back while it makes and checks the new commit
  in a copy, and takes it again to change the files; its error says
  what was done before. With the lock it first commits what another process
  wrote in between, so such a write does not stop it.
- **A sync that is ended in the middle of changing the folder is gone on with.** `.seogo/local/receive.json` says what is still to do, and
  whoever takes the lock next does it before anything is written; each file is the old one or the new one, never half of it. When something is in
  the way (a program has a file open, or somebody checked out another branch meanwhile), the write is refused with the reason. A file that a person saves at that very moment stays theirs. Do not
  delete that file unless the error says so. [How](DESIGN.md#how-the-folder-gets-to-another-commit).
- **A process that ends gives the lock up,** also when it is killed: the
  operating system does that. The next process takes over by itself and first
  finishes what an interrupted write left. There is no file to delete.
  `.seogo/local/writer.json` only names who took the lock last.
- **Nobody writes past answered writes** that are not in the files yet
  ([below](#writes-that-are-answered-first)). Every way to change the workspace has them saved
  first: by the server that has them or, when it is gone, by itself. If that
  does not work, the write is refused and the error says why.
- **The next writer knows what the last one wrote.** With the lock taken, a write
  looks in the audit log for files other processes wrote since its own snapshot
  and is planned again with them. Without this the page index, which is made from
  all pages, left out a page another process had just created. Files that
  come from `git pull` or an editor are not in the audit log: their pages are in
  the index from the first page write after they were loaded. `seogo sync` notes the
  files it brings (`pulled`), so a server that read the workspace meanwhile looks at them again.
  A last line of the log that was cut (a full disk, a power failure) spoils only
  itself, and a log that was replaced by another file is read from its start. When
  other processes wrote so much that reading it takes most of the 5 seconds, the
  write ends with `not_accepted`, and the next one goes on where it stopped.
  One exception: with a sqlite memory store and `sqlite_sync = "idle"`, a server keeps
  its new memory entries in its own log first and copies them to the database a few seconds
  later. Two servers that write memory by themselves (two stdio servers without an HTTP server,
  or one with `--direct`) do not see each other's newest entries until then: the same text can be added twice, an
  entry the other one just added is `not_found`, and when both change one entry, both new
  versions stay. Nothing is lost. One HTTP server for all avoids it.
- **Reads never take it.**

Other locks stay. A process that needs several takes them in this order, so two
processes never wait for each other:

| Lock | What it is for |
|---|---|
| `.seogo/local/pending.lock` | one process applies the queue; it holds this while it writes the entries one by one |
| the request number (state folder) | one run per number |
| **writer lock** | who may change the workspace |
| `<memory folder>/.locks/<owner>...lock` | memory writes of earlier versions, which do not know the writer lock |
| SQLite's own lock | the database file. A server also writes entries it has accepted earlier to it while idle, without the writer lock; rows are merged one by one |

The instance lock (state folder) is not part of this order: a server takes it once, at its
start. It allows one HTTP server per workspace and says nothing about who writes.

A write to [private memory](config.md#private-memory) is never answered with `accepted`: it is in its place before the answer, so the accept log
never has its text. With `[accept]` the answered writes that came before it for this owner are saved first, before all others that wait, and the request may wait up to 30 seconds for that instead of 5.
When that is not enough, it ends with `not_accepted`: nothing was written.

`seogo migrate` and `seogo export` hold the writer lock while the store they
write to is inside a workspace, so an entry added meanwhile waits and is not
lost. The store they only read from is not locked: an entry added to it after it
was read is not in the copy. Both also take the presence lock of the stores.
With answered writes that are not in the files yet, of the workspace of either
store, they stop and name `seogo flush`.

## Writes that are answered first

Off unless this computer's local config says `[accept] mode = "async"`
([config.md](config.md#local-config)); `seogo setup --apply --answer-first on` writes that, and `off` takes it back
([how](config.md#answering-first)). Then the HTTP server may answer a write when it is in the
*accept log*, on disk, and put it into the files later: after 10 minutes without a call, at the
latest 30 minutes after it was answered, when it is asked to (`seogo flush`), and before a
commit, a sync, a migration or its own end.

`accepted`: the answer comes when the write is in the log. `saved`: it comes when the files are written, because the
log takes only text, no big files, and nothing that is to be gone for good; the config is changed at once too. A write that would be `accepted` is made at once and
answered with `saved` too when the log cannot take it at the moment.

| tool | answer |
|---|---|
| `memory_add`<br>`memory_update`<br>`memory_forget` | `accepted` |
| `wiki_page_create`<br>`wiki_page_update`<br>`wiki_page_move`<br>`wiki_page_archive`<br>`wiki_ingest` | `accepted` |
| `node_create`<br>`node_update`<br>`node_suspend`<br>`node_resume`<br>`node_end`<br>`node_restore` | `accepted` |
| `node_rename` | `saved` |
| `node_end` (purge) | `saved` |
| `resource_register` (a link)<br>`resource_register` (a folder, a pattern or a catalog)<br>`resource_register` (a text of up to 1 MiB) | `accepted` |
| `resource_register` (another file) | `saved` |
| `resource_update` (a text of up to 1 MiB, or only values)<br>`resource_update` (several, `ids`) | `accepted` |
| `resource_update` (another file) | `saved` |
| `resource_delete` | `accepted` |
| `resource_delete` (purge) | `saved` |
| `workspace_keeper` | `saved` |
| `write_resolve` (`seogo` or `text`) | `accepted` |
| `write_resolve` (`person`) | `saved` |
| `workspace_undo` | `accepted` |

A wiki page, a node document or a raw source over 1 MiB is `saved` like such a resource. A repeated write that changes
nothing is `saved` when the file says so already, and `accepted` while the first one waits.

- **The answer says it:** `status` is `accepted` (seogo has it for sure, the files follow), with `saved: false` and `op`,
  the name of the write in the audit log and in conflicts; or `saved`. `storage_warning` says that saving fails at the moment. Without the
  setting these fields are not there. `repeated` answers are the first answer, also after the write was saved.
- **A command without the server** (`seogo memory list`, `check`, `get`) reads the accept log too and
  saves nothing. One that writes saves what waits first.
- **A sqlite memory store** keeps its own log next to the database, as before, and copies it to the database after a few
  seconds. Its answers have the same `status` and `saved`, but no `op`: sqlite entries are not in the audit log.

- **An answered write is not lost and not saved twice,** wherever the process is killed. The order is:
  the audit entries (they name the write, `op`), the files, the answer for the request
  number, the note in the accept log that it is done; each is on disk before the next one
  starts. What belongs to one step is flushed together: a folder in which many files got their names once, after the last of them.
  Whoever finds the log after a crash looks in the audit log which writes are in the files already. (Without the audit
  log, when somebody removed it after a kill in that moment, a line of the wiki log or of a resource may be added twice; whole files are compared.)
- **A power failure:** other than with writes that are answered when they are made, names are flushed too, not only texts. A test
  replays what a disk can hold after a failure at any call of a server (`tests/power.rs`): with the rules of Linux, and
  with those that NTFS is said to have. On macOS neither this test nor a count of the flushes was run. **It was never tried with a real power failure (not verified),** and a disk that says it
  flushed and did not is beyond it. When a saved file is what it was before after such a restart, either the power took the
  new one or a person put the old one back. seogo cannot tell, so the file stays and its text is kept aside like a conflict.
- **Every tool sees it at once,** also `file_read`, `file_find` and the lists of `[[resources.catalogs]]`: they show the file with
  the answered writes on top, mark it with `unsaved: true`, and say in `unsaved_note` that the file itself does not have it yet.
  `pick` takes only files that can be opened now. Programs that read
  the files themselves see it when it is saved: call `workspace_flush` or run `seogo flush` first. The
  `on_change` hook runs when the write is saved; it does not run for a write that was kept aside or was saved after a restart.
- **Someone else's change wins.** When a wiki page is not what the write started from any more and both changed
  different lines, saving puts them together (the audit entry has `merged: true` and, as `before`, what was in the file, so
  `seogo commit` leaves the file to the person who changed it). Line ends stay as that person has them, and of two
  `updated` days the later one counts. This does not wait for the 10 minutes: when the server notices a change of a file that waits
  (a wiki page or a memory entry), it saves the writes of that file, and only those, once nobody has changed it for `[idle] quiet_ms`, at the latest `max_delay_ms` after it noticed. Until then
  reads show seogo's text. When both changed the same lines, when the page
  was deleted, or when it is another kind of file (other line ends alone, as git writes them, are no change of any file), the file stays (no conflict marks are written into it), and the write is kept in `.seogo/local/conflicts/<op>/`: `base` (what it started
  from), `seogo` (what it wanted), `person` (what the file said), and `info.json`. Writes that
  build on each other, and all files of one write, are kept together: a page move moves nothing when one page it changes cannot be put together. `seogo check`, `seogo doctor` and `seogo sync`
  mention it, `context_bundle` starts with a line about it, `wiki_page_get` of such a page has `conflict`, and the local config's
  `[hooks] on_conflict` runs. A conflict does not stop a push.
- **Settling it:** the tool `write_resolve` (`seogo call write_resolve`) lists the writes that were kept aside, with `op` shows the texts of one, and with
  `keep` settles it: `person` leaves the files, `seogo` writes the kept texts, `text` writes the `text` you give, both put
  together. The last two are writes like any other, only for wiki pages, and are refused when the page changed again
  since. Nothing is deleted: the folder gets a `resolved.json` and is not mentioned any more.
- **The wiki index and log** are written when the pages are saved, once for all of them: the index from the pages there are then,
  the log with one line per write in the order of the answers, with the time of the answer (more than 50 files at a time are saved in several steps, each in that
  order). A write that is kept aside is in neither. Both keep the line ends they have. When `seogo sync` puts
  the two right after a merge, it looks only at what is saved; writes that are answered meanwhile add their lines later. A command that reads the log beside a server,
  or after a kill between the files and the note that they are saved, looks in the audit log and in the transaction that is on its way which lines are in the file already, and shows each once.
- **Nodes and resources:** an event of a node and a line of the resource registry are added to the end of the list as it is when they are
  saved, so lines someone else added meanwhile stay. Writes of nodes and resources that wait are saved together, because a rule
  may be about several of them (a team has one lead). When one does not go with what someone else added (the same number on two computers, a second lead), theirs
  stays and seogo's write is kept aside like any conflict; the others are saved. If the workspace has an error because of the two, this happens
  a few seconds after the server notices it. New numbers go on from the highest one that was ever answered on this computer, also of a write that waits or
  was kept aside. `write_resolve` can only close such a conflict (`keep: person`): make the write again if it is still wanted.
- **A resource's file** may not be there while its write waits: `node_get` and `resource_list` say so in `note`. Call
  `workspace_flush` before opening it by its path.
- **What is checked before the answer** is the same as without the setting, except that the workspace is not loaded once more
  with the new text when only wiki pages change: whatever a page says, the workspace loads. A page that is also a source of a node type is
  still checked that way, and so is every write of a node or a resource. A confirmation code stays valid when waiting writes are saved meanwhile, and works once, also after a kill.
- **A file that another program has open** (Windows) does not hold up the answer: the write is in the log, and reads show it.
  Only the writes to this file wait, and those that change the same files (a new page waits for an open wiki index); the
  others are saved as usual. The server looks once a second whether the file is closed and then saves by itself, so the
  write is in the file about 2 seconds after the file is closed, or at its usual time if that is later. If somebody
  changed the file meanwhile, the two are put together or seogo's text is kept aside, as above. After a kill the next server
  start goes on with it. `seogo flush` (which gives up when that lasts for about 7 seconds), `seogo doctor` and `/health` name the file.
- **What cannot be saved for another reason** (a full disk) is tried again after 1, 2, 4 seconds and so on, at most a minute
  apart; other writes are saved meanwhile. `/health` (`writes`) and `seogo doctor` show it. `seogo commit` then
  commits what is saved, names the rest (`waiting_left`) and ends with exit code 1. `seogo summary` names writes that wait for too long. `seogo sync`
  stops before it fetches, and pushes nothing. The server's daily commit tries again every 10 minutes
  within its window.
- **While the disk stands still in the middle of saving,** the server goes on answering: reads, `context_bundle`, and every write that is `accepted`. What is `saved` before the answer waits its turn and ends
  with `not_accepted` after 5 seconds (private memory: 30). A sqlite memory store takes one more write into its own log beside the one that saves. With `mode = "sync"` reads go on too; other writes end with
  `not_accepted` until the one that is being saved is done, and `workspace_check`, which reads the files anew, may name an error meanwhile that is gone afterwards.
- **On a slow disk** `seogo flush`, `commit` and `sync` have no limit as long as saving gets on: each file that is brought to disk counts.
  Writes that are answered after it began do not make it take longer.
  They say on stderr once a minute how many writes are left (the answer is on stdout alone). They give up when nothing got to disk for a
  minute, or when saving failed five times and no write was saved for a minute. A server that ends goes
  on saving for up to 30 seconds and gives the transaction on its way up to 30 more; the rest is saved after the next start, as it is
  when the system ends the server sooner. Open connections and a sqlite memory store can make the end of a server take longer.
- During a merge, rebase, cherry-pick or revert in progress nothing is saved; it goes on when that is over. The same while
  `.git/index.lock` is there: a git that was ended in the middle leaves it, and putting its files back (`git reset --hard`) would
  take back what is saved before. So when such files have to be put back, stop the server before you delete the lock, and start it
  again after that; it saves then. After a minute `/health` (`failing`) and `storage_warning` say what is in the way, with the
  name of the lock; what to do is in `seogo flush`, `/health` and (a lock older than 10 minutes) `seogo doctor`, not in the answer to an agent, also not in that of `workspace_flush`. `seogo flush`, `commit` and `sync` wait about 30 seconds from when they meet the lock for it to go away.
- **An error inside seogo while it saves** (a bug) is a failure like others: all other writes are saved, it is tried again, and the answer of
  the next write (`storage_warning`), `/health` and `seogo doctor` say it at once. They say only that there was one. The message itself goes to the error output (stderr) of the server and nowhere else.
- **The limit:** while saving is held up, for whatever reason, and more than 5000 writes or 256 MB wait, new ones are refused
  (`storage_full`).
- **While another process has the writer lock** (`seogo sync` while it puts the commits together and checks them), writes are
  answered as usual and saved at most about a minute after it is over. Meanwhile `/health` and `storage_warning` say after a minute that
  saving fails, and who has the lock; after an hour the state is `stuck`. **Do not restart the server then:** a new one cannot take
  over the log until the lock is free (`starting`), and refuses writes until then.
- **Where it is:** `accepted/<workspace number>/` in the state folder (`%LOCALAPPDATA%/seogo`), or `[accept] dir`. The
  number is in `.seogo/local/workspace-id.json`. The log holds the content of the writes.
- **When the log is not there,** or a part of it (its drive is not connected, somebody cleaned up), it does not count as empty:
  `seogo flush`, `commit` and `sync` end with exit code 1, every write is refused, `seogo doctor` and `/health` say it, and no
  new log is begun. The error names the folder. Bring it back and try again. Only when it is gone for good run
  `seogo flush --accept-loss`: what is still there is saved, and it goes on without the rest, which the answer names in
  `accepted_loss`. When only `meta.json` is gone or cannot be read, it is made again and every write that is there is saved
  (`note`). If the first or the last part of the log is gone together with `meta.json`, seogo cannot see that: the answered
  writes in it are lost, and the `note` says that this may be so.
- **Damaged lines:** the other lines are saved, and a copy of the file stays in `damaged/` of the log. `seogo doctor`,
  `/health` and `seogo commit` mention it until somebody has looked at the copy and removed it.
- **When the workspace cannot be loaded** (a file is no text, for example), nodes and resources wait, because nobody can tell
  whether another computer used the same number. The reason is in `/health` and `seogo doctor`; pages and memory entries are saved.
- **A failed rollback** ([below](#what-is-not-guaranteed)) holds up everything that waits, memory entries too: they are saved the same way as the rest.
- **When a server starts while a command still saves** what the last server left, it waits 5 seconds and then goes on without the
  log: it answers writes when they are in the files, `/health` says `starting` (`writes`) and `seogo doctor` warns. It tries again every
  second while another process has the log, after other errors at most a minute apart, and answers first from then on, without a restart.
  `seogo flush --stop` ends that too.
- **The mark:** as long as a server accepts writes this way or any wait, there is a folder
  `.seogo/local/txn/accept-log/`. Versions up to 0.3.1 take it for an interrupted write and refuse to
  change files and to commit. Do not delete it by hand; `seogo flush --stop` takes it away.
- **When the outcome is unknown** (the log cannot be written and cannot be read back), the caller gets no
  success: the error says that it is not known whether the write counts. The same request number
  tells later.

## At most 5 seconds until a write starts

In a server, everything up to step 3 may take 5 seconds in total: waiting for a
lock, slow files, the first load of the workspace. A write that is not accepted
by then ends with the error code `not_accepted`:

- nothing was written, and
- nothing will be: this try is given up for good, also when the lock is
  freed or the disk answers a moment later. Send the same request again, with the same `request_id`.

When seogo cannot even look whether an earlier try with that number counts, because answered writes that a killed server left
cannot be saved now or the 5 seconds were over before, the message says "this request was not started" instead. The earlier try may
still be saved then: use the same number, not a new one.

Once a write is accepted it can no longer end this way: it is written, or it
fails with another error. The answer still comes after the files are saved, so
a disk that hangs at that point can delay it beyond 5 seconds. The limit is for
requests to a server (and `seogo call`). Without a server, `seogo call` first saves what a killed one left, and that has a time of
its own: up to 30 seconds for the lock, then as long as saving goes on (it gives up after 30 seconds without progress). Other commands (`seogo commit`,
`seogo sync`), the server start and the queue of waiting memory entries wait
for a lock for up to 30 seconds (the queue for 5), and the error names the lock file. A queued
entry that cannot be written stays in the queue and is tried again.

Taking changed files of a memory export folder into the database (after
`git pull`) is not part of the request that happens to notice them: it is
finished even when that request ends with `not_accepted`.

## One write per request number

Every write tool takes an optional `request_id`: 8 to 128 letters, digits,
`-`, `_`, `.` or `:`, chosen by the caller (`--request-id` of `seogo call` and
`seogo memory add`). The answer of every write shows it; `workspace_undo` takes
it ([below](#undoing-a-write)).

When none is given seogo makes one up. The caller learns it from the answer, so
there is nothing to send again: such a number is only for `workspace_undo`, is
not remembered as below, and as a `request_id` it is refused
(`request_id_reused`). Where the answer of a server can get lost on the way
(`seogo call`, a stdio server that hands the write on), the number is sent along
and remembered, and the error `no_answer` names it. `seogo memory add` does the
same: an entry it queues keeps its number.

- **Same number, same request:** written once. Later tries get the first
  answer with `"repeated": true`. This holds across restarts, for a server
  and the command line together, and for requests sent at the same time (the
  later ones wait; if the first one takes too long they end with `busy` and
  can be sent again).
- **Same number, another request:** error `request_id_reused`, nothing is
  written. The tool and every argument count, except `room_token`.
- **An error, a dry run or a request for approval** wrote nothing and is not
  remembered: the same number can be used again.
- **A repeated answer is only given to a caller who may use the tool** (room,
  room token and actor are checked again). An approval code is not used twice.
- **Remembered for 7 days** (`[requests] keep_days` in the
  [local config](config.md#local-config)), on this computer only: in
  `requests/<workspace>/` of the state folder (`%LOCALAPPDATA%/seogo`,
  `$SEOGO_STATE_DIR` overrides). The files hold the answers, which name files
  and, for memory tools, contain the entry; tokens are not stored.
- **When the process stopped between the write and its answer,** the audit log
  decides: its entries carry the number and a hash of the request. If the write is there and was not
  rolled back, the caller gets an answer made from it (with a `note`); if not,
  it is written now. The same holds when the record of a number is damaged.
- **Memory entries are an exception.** A Markdown store writes its audit entry
  right after the files, a sqlite store writes none. If the process stops in
  between, `memory_add` is repeated with the date of the first try and
  recognised as a duplicate (if the record is damaged: with today's date);
  `memory_update` and `memory_forget` may end with an error that the entry is
  already archived, whose `note` says that the first try may have worked.
- **Not covered: a power cut right after a write.** The audit log is not
  flushed to the disk, and neither are renames (see [below](#what-is-not-guaranteed)).
  If a power cut takes the audit entry and the recorded answer but not the
  files, the same number is done again: a new page then ends with "already
  exists", an update is written a second time.
- If the number cannot be recorded, nothing is written (`not_accepted`);
  `seogo memory add` queues the entry.

Without a number a write behaves as before: `memory_add` still recognises the
same owner, date and text.

## Undoing a write

`workspace_undo` with `id` (the `request_id` in the answer of a write) undoes that write with a new one. The new write goes
the same way as any other: dry run, approval, checks, audit log, and the answer before or after saving. It has a number of its own, so it can be undone too.
Without `id` the tool changes nothing and lists the last 20 writes of the room: what each changed, in one line, and whether it can be undone.
The line has no texts, except the first 50 characters of a memory entry (none of a [private](config.md#private-memory) one).

| the write | undoing it |
|---|---|
| changed a page, a document of a node or a copied file | the text from before, with the line ends the file has now (a copied file: exactly the file from before) |
| changed fields or the status of a node | an event that puts them back |
| changed a resource's description, or archived the resource | a line in the registry that puts it back |
| made a node, a page, a source or a resource | it is **archived**, not deleted; its files stay |
| moved a page | it goes back, and all links with it, also those written since |
| `memory_add` | the entry is archived |
| `memory_update`, `memory_forget` | the old text is an active entry again, with a new id (with `update_mode = "replace"` the same one) |

- **Nothing that was changed since is overwritten.** Each file must have the text and each field the value that the write gave
  it, whoever changed it, in the answered writes or in the files. Else the undo is refused with the reason. Another field of
  the same node does not matter. A write that changed several files is undone as a whole or not at all.
- **The error says what to do:** `conflict` when something was changed since (the later changes can be undone first, the newest first, when the user wants that), `not_found` when there is no
  record of the write, else `unavailable` with the reason. The same undo is refused again. `wiki_page_move` can move a page back whose move cannot be undone.
- **Permission:** the caller needs what the write itself needed (group and node type), also for a write of another room. An approval is
  needed when the write needed one, or when what undoes it does (`node_end` for a new node).
- **A write that waits** stays in the accept log; the undo is answered after it, and both are saved in that order. A write that was **kept
  aside** is in no file: `write_resolve` settles it. **Committed or pushed** writes are undone by a new change that the next commit takes;
  no history is rewritten.
- **What cannot be undone:** a purge; a change of the keeper (`workspace_keeper` with the one before does it); undoing a hire or a return while that persona is the keeper; a write that changed a file that is no text or is over 1 MiB, or more than 4 MiB in all; a write whose
  old or new text looks like a secret. The answer of such a write says so at once in `undo_note`; the write itself counts.
  Later the undo is refused for a write that is older than 7 days, was made on another computer or by hand, or was made before the update to 0.4.0.
- **Where the old texts are:** in `undo/<workspace>/` of the state folder (like the request numbers), only on the computer that made the write, readable only by this
  user on Linux and macOS, never in the workspace, in git or in a mirror. The oldest are removed when all of them take more
  than 64 MiB. After 7 days an undo is refused, and the record is removed within a day while a server runs or writes are made on this computer, also when the
  workspace itself is gone. seogo removes only files with the names it gives, and only there. That touches neither the accept log nor the request numbers. A purge removes the kept texts of
  its files; a purge by 0.3.1 or on another computer does not, so the text can stay in a record for up to 7 days. `memory_forget` with `purge=true` removes the records that have the entry. When a text cannot be kept (a full disk), the write counts all the same and `undo_note` says it.
- A power failure right after the answer can lose or damage the record, not the write. Then the undo says so and changes nothing. A kill
  loses no record of an answered write. A memory write that was killed before its answer may be made and have no record.

## What you can rely on

- **No partial files.** Each file is replaced by a rename. A reader sees the
  whole old content or the whole new content.
- **The old content is never the only copy that gets lost.** Backups are
  copies, so the target file is never missing during the commit. A rollback
  that cannot finish keeps the backup and names its folder.
- **Crashes are undone.** If the process dies after step 6 began, the journal
  stays as `committing`. The next write, the next `seogo serve` start or the
  next `seogo commit` rolls it back before doing anything else (`seogo commit`
  never commits a half-applied transaction, and refuses while a rollback is
  not finished). A `committed` journal is never rolled
  back; only its folder is removed. It records
  `{"rolled_back": true, "recovered": true}` in the audit log. If the process
  dies before step 6, the staged files are dropped and nothing changed.
- **People's edits win.** Recovery removes a file the transaction created,
  or puts back the old content of a file it changed, only if that file still
  holds what the transaction wrote. A file the transaction had not replaced
  yet is left as it is, whoever changed it. If someone edited a file after the
  transaction had replaced it, recovery leaves it in place, marks the journal
  `rollback_failed` and keeps the backup.
- **An answered write stays visible.** A reload that started before a write and
  ends after it does not take the write back: the files of the write are read
  again first.
- **Audit before change.** Every applied transaction has an audit entry with
  the hashes of every file before and after. A rolled-back transaction also
  has a rollback note, so `seogo commit` skips it. If the note cannot be
  written, the journal stays only for the note, which the next write adds; the files
  may be changed meanwhile. A write refused before
  step 4 (`not_accepted`, `conflict`, `check_failed`) has no audit entry,
  because no file changed.

## Files that another program has open

On Windows a file cannot be replaced while a program has it open without allowing
that: some editors and viewers, backup and search tools, a Python script. Most of them let it go
within milliseconds. A write waits for that up to 2 seconds, within its 5 seconds. Then it ends with the
error `busy`, which names the file: nothing was written, and the next write is
not affected. Close the file there and send the request again. The wait is before the
write takes the writer lock, so writes to other files go on meanwhile. With the lock it only looks
again (0.2 seconds) and lets go of the lock if the file is open again. Only a file that is opened
in the moment after that, while its write is under way, is waited for with the lock (up to 2 seconds). On Linux and
macOS an open file is replaced like any other.

## What is not guaranteed

- **Several files do not switch at the same instant.** Between two renames,
  a reader can see file A new and file B old. A crash at that moment is undone
  by recovery, but only when the next write or server start happens.
- **Durability depends on the file system.** Staged files and the journal
  are flushed with fsync. The renames and the folder entries are not flushed.
  After a power cut, a file system can lose the last rename. Recovery then
  finds the old content, which is still a consistent state.
- **Only seogo writers take the lock.** An editor, a script or `git pull`
  can change files at any time. A change of a file the write replaces is
  caught when it lands before the comparison in step 6, right before this file
  is replaced. On Windows seogo holds the file open from before this comparison until it is replaced:
  a program that saves in that moment (about a millisecond, more on a busy slow disk) gets the usual error for a file that is in use, and can save
  again. Reading goes on. A gap stays where a file cannot be held like that: a save that lands between the
  comparison and the rename is then lost without a copy. That is so on Linux and macOS, where nothing keeps
  other programs from writing; on Windows for a program that saves with a rename of the newer (POSIX) kind or with
  `ReplaceFile`, or that deletes the file or renames it away and writes a new one (many editors save in one of these
  ways), for one that has had the file open for writing for longer than 0.2 seconds and lets it be replaced, and on file systems
  that do not replace an open file. The gap is the time of one rename, about 0.2 ms in a test
  on an SSD, however many files the write has. Before this comparison was added, it was the
  time to stage and flush all files: 15 to 70 ms there, and 1.5 to 2.6 seconds on a slow disk.
- **Outside changes of other files may not be in the check yet.** The check
  compares the files the write depends on, not the whole workspace. If someone
  just edited another file and the server has not loaded it, the write is
  checked against the older content of that file, and the wiki index does not
  list a page added by hand a moment ago until the next wiki write.
  `workspace_check` reads everything.
- **Journals are checked before recovery acts on them.** `.seogo`,
  `.seogo/local` and `.seogo/local/txn` must be real folders, not links or
  junctions (the same holds for every other per-computer state folder: pending
  approvals, setup and schedule state). Each journal must be named after its
  folder, every path in it must be a workspace path without `..` or a link
  on the way and outside the protected paths (the built-in ones and this
  workspace's own: `[write] protected` and the config file, as for a
  write), staged and backup names must be the ones seogo gives
  (they are rebuilt, not taken from the file), and each new folder must be a
  parent of one of its files. After a kill the staged files are removed, also
  half written ones: plain files with the number of that journal in their name,
  next to its files. A journal that cannot be read or fails these checks is
  not touched: every write (and `seogo commit`) stops with an error naming
  it until a person compares and removes it. `seogo serve` still starts and
  serves reads. A journal folder without `journal.json` (a crash before the
  journal was first saved) is removed only when its name is a transaction id
  and it holds nothing but plain journal save files
  (`journal.json.tmp-` and 16 hex digits); those files and the empty folder
  are removed one by one, never recursively. Anything else in it blocks
  writes like an unreadable journal.
- **A rollback that cannot finish is tried again.** The journal is marked
  `rollback_failed` and notes which files are back (`settled`); those are
  nobody's but yours from then on. Every write, `seogo commit` and server start
  tries the rest again.
  - *Another program has a file open:* only writes to that file wait
    (`busy`), and `seogo commit` does not commit. Until then the file holds the text of the
    write that failed. Other files can be written. When the program lets the file go, the next
    write puts it back; there is nothing to do by hand.
  - *Someone edited a file after the transaction had replaced it, its backup cannot
    be read, or seogo may not replace the file (it is read-only, access is denied):* a person has to look.
    Once seogo may replace it, the next write puts it back. Every transaction write (node, resource and
    wiki writes, event-log changes), `seogo commit` and each server start stop with an
    error naming the folder and the file; reads keep working. Memory entries
    are not blocked: they use no journal (see below). (With writes that are
    answered first they are answered, and saved when it is resolved.) If several
    journals were waiting, the error also lists the ones that were finished
    before it stopped.

  To resolve it: `seogo check` and `seogo doctor` list the
  folders in `.seogo/local/txn/` and say which need a person (a finished
  write whose folder is still there, or an interrupted write the next write
  rolls back, need nothing). Each holds `journal.json` (the file list) and
  the old contents, named `0`, `1` and so on in journal order. Compare them
  with the current files, put into the file what you want to keep, then delete the
  folder. A file that has its old content again needs nothing more: the next write sees it and
  removes the folder itself.
- **Temporary files are always new.** Staged files, restore copies and
  journal saves are created under names that do not exist yet (restore copies
  and journal saves under a random name) and never open an existing file, so
  a file or hard link placed at that name is not written through. Backups and
  `journal.json` are read, and the audit log is appended to, only if they
  are plain files with one name (not a link, not a second hard link). On
  Windows and Unix a link count that cannot be read counts as a second
  name.

## Protected paths

Write tools never change `.git` (at any depth), `.seogo/`, `seogo.toml`, the
config file in use, or any path listed in `[write] protected`. Link resources
cannot point at these paths, and copy resources never read from them. These
checks compare whole path segments and ignore case. File and folder names
must also work on every OS: Windows device names (`CON`, `NUL`, `COM1`, ...)
and names ending in a dot or a space are refused.

## Memory entries (Markdown backend)

Memory writes that are [answered first](#writes-that-are-answered-first) are saved with the transaction
journal above. The others do not use it; they have their own,
smaller guarantee. A memory write takes the writer lock and that owner's
lock (`<memory folder>/.locks/`, which git ignores by itself), and
waits for them within the same 5 seconds as other writes. Its audit entry is
written under the same lock, so a commit never sees one without the other. Every
new content is staged first; nothing is switched if any of the files changed
since it was read; if a switch fails, the files already switched get their old
content back. `seogo memory upgrade` converts one owner at a time this way, and
`seogo migrate` into a Markdown store switches the whole store as one such
change. A crash in the middle of the switches is not recovered automatically
(the staged `.*.tmp<pid>` files show it); `seogo check` reports entries that do
not parse.

The export folder of a sqlite store is written the same way by `seogo commit`:
every new content is staged first, nothing is switched if a file changed since
it was read, and a failure stops the commit. Here a crash in the middle needs
nobody: the next `seogo commit` removes staged files, writes the rest and
commits all of it.

`seogo migrate` reads both stores strictly before it changes anything: the
source must exist (a missing folder or database is not an empty store), and
an entry file that does not parse, a folder that cannot be listed or an id
used twice, in the source or the target, stops it with nothing changed, even
with `--force`. After the switch every entry must read back identical and
nothing else may be there; if not, the target is put back to the entries it
had before and the command fails.
