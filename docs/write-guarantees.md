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
7. Reload the workspace and run its checks. If they fail, roll back every file
   from the backups.
8. Delete the journal folder. This is the commit point.

## What you can rely on

- **No partial files.** Each file is replaced by a rename. A reader sees the
  whole old content or the whole new content.
- **The old content is never the only copy that gets lost.** Backups are
  copies, so the target file is never missing during the commit. A rollback
  that cannot finish keeps the backup and names its folder.
- **Crashes are undone.** If the process dies after step 6 began, the journal
  stays as `committing`. The next write, or the next `seogo serve` start,
  rolls it back before doing anything else. It records
  `{"rolled_back": true, "recovered": true}` in the audit log. If the process
  dies before step 6, the staged files are dropped and nothing changed.
- **People's edits win.** Recovery removes a file the transaction created
  only if that file still holds what the transaction wrote. If someone edited
  it in the meantime, recovery leaves it in place, marks the journal
  `rollback_failed` and keeps it.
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
- **A failed rollback needs a person.** `seogo check` lists the leftovers
  in `.seogo/local/txn/`. Each folder holds `journal.json` and the old
  contents, named `0`, `1` and so on in journal order. Restore or delete them
  by hand. Later writes do not retry them.

## Protected paths

Write tools never change `.git` (at any depth), `.seogo/`, `seogo.toml`, the
config file in use, or any path listed in `[write] protected`. Link resources
cannot point at these paths either. These checks compare whole path segments
and ignore case.
