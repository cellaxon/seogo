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
   `seogo check` error (for example a new person that no room lists yet); run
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
  `seogo sync` takes the lock again after its local commit; its error says
  what was done before. With the lock it first commits what another process
  wrote in between, so such a write does not stop the rebase.
- **A process that ends gives the lock up,** also when it is killed: the
  operating system does that. The next process takes over by itself and first
  finishes what an interrupted write left. There is no file to delete.
  `.seogo/local/writer.json` only names who took the lock last.
- **A process can stay the writer** between its writes (`writer::Held::keep`).
  A server that has accepted changes it has not saved yet needs this: until they
  are saved nobody else writes. No server does so yet.
- **The next writer knows what the last one wrote.** With the lock taken, a write
  looks in the audit log for files other processes wrote since its own snapshot
  and is planned again with them. Without this the page index, which is made from
  all pages, left out a page another process had just created. Files that
  come from `git pull` or an editor are not in the audit log: their pages are in
  the index from the first page write after they were loaded. `seogo sync` notes the
  files its rebase touches (`pulled`), so a server that read the workspace in the middle of
  the rebase looks at them again.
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

`seogo migrate` and `seogo export` hold the writer lock while the store they
write to is inside a workspace, so an entry added meanwhile waits and is not
lost. The store they only read from is not locked: an entry added to it after it
was read is not in the copy. Both also take the presence lock of the stores.

## At most 5 seconds until a write starts

In a server, everything up to step 3 may take 5 seconds in total: waiting for a
lock, slow files, the first load of the workspace. A write that is not accepted
by then ends with the error code `not_accepted`:

- nothing was written, and
- nothing will be: the request is given up for good, also when the lock is
  freed or the disk answers a moment later. Send the same request again.

Once a write is accepted it can no longer end this way: it is written, or it
fails with another error. The answer still comes after the files are saved, so
a disk that hangs at that point can delay it beyond 5 seconds. The limit is for
requests to a server (and `seogo call`). Other commands (`seogo commit`,
`seogo sync`), the server start and the queue of waiting memory entries wait
for a lock for up to 30 seconds (the queue for 5), and the error names the lock file. A queued
entry that cannot be written stays in the queue and is tried again.

Taking changed files of a memory export folder into the database (after
`git pull`) is not part of the request that happens to notice them: it is
finished even when that request ends with `not_accepted`.

## One write per request number

Every write tool takes an optional `request_id`: 8 to 128 letters, digits,
`-`, `_`, `.` or `:`, chosen by the caller. `seogo call` and `seogo memory
add` make one up when none is given (`--request-id`). The answer of a write
with a number shows it.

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
  [local config](config.md#local-config)), on this PC only: in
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
  junctions (the same holds for every other per-PC state folder: pending
  approvals, setup and schedule state). Each journal must be named after its
  folder, every path in it must be a workspace path without `..` or a link
  on the way and outside the protected paths (the built-in ones and this
  workspace's own: `[write] protected` and the config file, as for a
  write), staged and backup names must be the ones seogo gives
  (they are rebuilt, not taken from the file), and each new folder must be a
  parent of one of its files. A staged file is removed only if it holds what
  the journal says. A journal that cannot be read or fails these checks is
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
    are not blocked: they use no journal (see below). If several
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

Memory writes do not use the transaction journal above; they have their own,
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
