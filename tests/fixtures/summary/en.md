**seogo summary: 2026-01-05**

Times are UTC+9. Only what was written on this computer is counted.

**To look at: 16**

There may be more. Not known: memory, failed commits and syncs.

- 01-05 23:30: the commit failed: `git read-tree 1a2b3c: stopped after 120s`. 2 times, the last at 01-05 23:50. It has not worked since.
- Answered writes that should be in the files by now: 3, the oldest since 01-05 22:00. Nothing is lost: they are in a log on this computer. `seogo doctor` says what is in the way.
- Answered writes that are not in the files, because someone else changed the same lines: 1. Their text is kept. `seogo call write_resolve` shows and settles them.
- Left out of the commits, probably by mistake: `wiki/log.md`. seogo writes this file itself. Look at its changes.
- Files left out of the commits, because they were changed outside seogo: 1.
- Files that are not to go into git, but no rule excludes them: 3. They are not committed; `seogo check` names the rule that is missing.
- The mirror of the files that are not in git is not complete, last run 01-05 23:50: `1 file(s) were left`. Commits and pushes are not affected; `seogo mirror` runs it again and names the files.
- Files that differ here and in the mirror: 2. None is overwritten; `seogo mirror` names them.
- Files waiting for a commit for more than a day: 21, the oldest since 01-04 12:00.
- Commits that are only on this computer: 7.
- The check of the folder found errors: 4. `wiki/a.md: no title`, `wiki/b.md: no title`, `wiki/c.md: no title`, and 1 more.
- The check of the folder has warnings: 1. `wiki/d.md is long`.
- This computer has no token for the seogo server.
- Rooms without a token on this computer: 2.
- Memory entries that wait on this computer and are not saved: 3.
- The seogo server does not start by itself on this computer.

**Writes: 47**

| Room | Writes | What |
|---|---:|---|
| Dev | 40 | memory added 38, nodes changed 2 |
| Ops | 6 | page edits 5, new pages 1 |
| (no room) | 1 | a_later_tool 1 |

- **New pages: 6, changed pages: 1**
  - New: `wiki/a.md`, `wiki/b.md`, `wiki/c.md`, `wiki/d.md`, `wiki/e.md`, and 1 more
  - Changed: `wiki/plan.md` (4)
  - Moved: `wiki/old.md` → `wiki/new.md`
- Memory: owners 12, entries added 38, changed 0, archived 1
- Commits by seogo, with those of other computers: 2 (01-05 13:21, 01-05 15:44)
- Not committed now: files 21, writes 40
- Not pushed now: commits 7, last push 01-03 23:34
- **Left out of the commits: 2**
  - 01-05 02:21 `wiki/log.md`: it had uncommitted changes before seogo wrote it
  - 01-05 13:21 `wiki/plan.md`: a reason of a later version (committed since, or not changed any more)
- Writes that failed: 4 (changed meanwhile 2, wrong argument 1, strange 1)
- Slow writes: 49 of 67 took 10 seconds or longer, the longest 145 seconds
- Check of the folder: errors 4, warnings 1. That is from 2026-01-04 23:50; the server did not answer in time now
- **Not known**
  - memory: `the disk is full`
  - failed commits and syncs: noted since 01-05 10:00; failures before that are not known
  - failed commits and syncs: `commit-failed.json: it is empty`

Can be fixed: 5. Say "fix it" (`seogo doctor --fix`).
