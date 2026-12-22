# What a seogo write guarantees

This page says what seogo promises when a write tool changes files, and what it
does not promise.

## One write = one transaction

A write tool (create, update, end, wiki page, resource and so on) first plans
every file it will change. Then it applies the plan:

1. Take the workspace write lock `.seogo/local/write.lock`. A writer waits up
   to 30 seconds. After that it fails, and the error names the lock file.
2. Finish any transaction that an earlier crash left behind (see below).
3. Check for conflicts. If any planned file changed since it was read, stop
   and write nothing.
4. Write a journal to `.seogo/local/txn/<id>/journal.json`. Stage each new
   content as a temporary file next to its target, flushed to disk. Copy each
   old content into the journal folder as a backup.
5. Add the audit entry. If the audit log cannot be written, stop and write
   nothing.
6. Mark the journal `committing`. Replace each file with one atomic rename,
   or remove it.
7. Reload the workspace. If it no longer loads, or a line of an event log or
   the resource registry can no longer be applied that could before, roll back
   every file from the backups. Relation and bundle checks are not part of
   this step: a write can succeed and leave a `seogo check` error (for
   example a new person that no room lists yet); run `workspace_check` or
   `seogo check` after a batch of writes.
8. Mark the journal `committed` (one atomic rename). This is the commit
   point: if it cannot be recorded, every file is rolled back and the write
   fails. Then the journal folder is deleted; if that fails, the write still
   succeeded, the result says so in `note`, and the next write deletes the
   folder without touching the files.

## What you can rely on

- **No partial files.** Each file is replaced by a rename. A reader sees the
  whole old content or the whole new content.
- **The old content is never the only copy that gets lost.** Backups are
  copies, so the target file is never missing during the commit. A rollback
  that cannot finish keeps the backup and names its folder.
- **Crashes are undone.** If the process dies after step 6 began, the journal
  stays as `committing`. The next write, the next `seogo serve` start or the
  next `seogo commit` rolls it back before doing anything else (`seogo commit`
  never commits a half-applied transaction, and refuses while a failed
  rollback is waiting for a person). A `committed` journal is never rolled
  back; only its folder is removed. It records
  `{"rolled_back": true, "recovered": true}` in the audit log. If the process
  dies before step 6, the staged files are dropped and nothing changed.
- **People's edits win.** Recovery removes a file the transaction created,
  or puts back the old content of a file it changed, only if that file still
  holds what the transaction wrote (or already the old content). If someone
  edited it in the meantime, recovery leaves it in place, marks the journal
  `rollback_failed` and keeps the backup.
- **Audit before change.** Every applied transaction has an audit entry with
  the hashes of every file before and after. A rolled-back transaction also
  has a rollback note, so `seogo commit` skips it.

## What is not guaranteed

- **Several files do not switch at the same instant.** Between two renames,
  a reader can see file A new and file B old. A crash at that moment is undone
  by recovery, but only when the next write or server start happens.
- **Durability depends on the file system.** Staged files and the journal
  are flushed with fsync. The renames and the folder entries are not flushed.
  After a power cut, a file system can lose the last rename. Recovery then
  finds the old content, which is still a consistent state.
- **Only seogo writers take the lock.** An editor, a script or `git pull`
  can change files at any time. A change that lands before step 3 is caught
  as a conflict; one that lands after step 3 is not.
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
- **A failed rollback needs a person, and blocks file writes until then.**
  A rollback that cannot finish (a person edited a file after the crash, or
  a file cannot be replaced) marks the journal `rollback_failed`. From then
  on every transaction write (node, resource and wiki writes, event-log
  changes), `seogo commit` and each server start stop with an error naming
  the folder, until a person resolves it; reads keep working. Memory entries
  are not blocked: they use their own lock and no journal (see below). If several
  journals were waiting, the error also lists the ones that were finished
  before it stopped. To resolve it: `seogo check` and `seogo doctor` list the
  folders in `.seogo/local/txn/` and say which need a person (a finished
  write whose folder is still there, or an interrupted write the next write
  rolls back, need nothing). Each holds `journal.json` (the file list) and
  the old contents, named `0`, `1` and so on in journal order. Compare them
  with the current files, restore what you need by hand, then delete the
  folder. seogo does not retry or delete it by itself.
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
smaller guarantee. A memory write changes one owner's files under that
owner's lock (`<memory folder>/.locks/`, which git ignores by itself). Every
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
