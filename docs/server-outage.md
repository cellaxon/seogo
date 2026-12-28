# When the seogo server is slow or stuck

The files stay the source of truth, so a room can keep working when the MCP
server does not answer. This page shows how to:

- notice that the server is down,
- record what the room saw,
- keep working from the files,
- and find all of this again later with `seogo doctor`.

Nothing here needs new settings. A fresh clone on another computer behaves the same
way. Every file below is per computer: `.seogo/local/` is never committed, and the
call log folder is outside every workspace.

## 1. A light check at session start

Call `workspace_ping` once when a room or session starts. It loads nothing and
checks nothing. It only answers `{"ok": true, "seogo": "<version>", "time":
"..."}`, so it shows that the server is reachable and that its tool calls
work.

| Check | Cost | Use |
|---|---|---|
| `workspace_ping` | no workspace load | room start, before a long task |
| `workspace_types` | loads the workspace (cached after the first call) | when the room also needs the types |
| `workspace_check` | loads everything and runs every check | not as a liveness check |

Give the call a short time limit on the client side. A few seconds is
enough: `workspace_ping` does no work.

## 2. When the check (or any call) times out or fails

1. Record it with one line:

   ```sh
   seogo log-incident --tool workspace_ping --room <room> --kind timeout
   seogo log-incident --tool workspace_check --room <room> --kind error --note "no answer after 60s"
   ```

   - `--kind` is `timeout` or `error`.
   - `--note` is optional: one line, at most 200 characters.
   - The command has no option for tokens, room tokens, confirm codes or
     request and answer texts. A note that looks like a secret is refused.
   - The line goes into the call log, the same files where the server logs
     its calls (`%APPDATA%/seogo/logs` on Windows, `~/Library/Logs/seogo` on
     macOS, `~/.local/state/seogo/logs` on Linux; `$SEOGO_LOG_DIR` overrides;
     see [config.md](config.md)). It is marked `"event": "incident"` and
     keeps the time, the tool, the room, the kind, the note, the workspace
     folder and the seogo version. The call log is pruned as usual (14
     days). With `SEOGO_LOG=off` nothing is recorded, and the command says
     so.

2. Read the files instead of calling the server:

   - `seogo bundle <bundle> --room <room> --direct` prints a bundle from the
     files without asking the server. Name the bundle the room prepares
     with (`context_bundle`), for example `session`: without a name seogo
     uses `bundle` from `.seogo/client.toml`, else `room`, which in a
     workspace with a session bundle leaves out the room's rules.
   - `seogo get`, `seogo query` and `seogo search` always read the files.
     `seogo call` with a read tool asks the server first and reads the files
     when it gets no answer (`--wait` seconds, default 60, at most a day;
     `--direct` skips the server) or the server uses another config file.

3. Write memories with `seogo memory add`. It hands the entry to a running
   server, and writes it itself when none runs. If neither works now, it
   queues the entry (section 3).

## Writes from the command line: `seogo call`

| The server | What `seogo call <write tool>` does |
|---|---|
| does not run, or refuses the connection | writes by itself, as before |
| answers | prints the server's answer, exit code as before |
| gives no answer within `--wait` seconds, or the connection breaks | **does not write.** Error `no_answer`, exit code 1: it is not known whether the server wrote it |
| does not accept the connection in time | does not write. Error `no_answer`: the request was not sent, nothing was written |
| is another version that does not know the tool or an argument | prints the error, and on stderr that the versions differ. Nothing was written |
| does not prove that it is the server of this workspace (0.2.1 and earlier, another token, or another program has the port by now) | error `server_refused`, nothing was written. It got neither the server token nor the request |
| uses another config file than the command (`--config`) | error `server_refused`, nothing was written: the server would apply its own settings and permissions. Leave out `--config`, or add `--direct` |
| runs, and the request is larger than 4 MiB | error `server_refused`, nothing was written. `--direct` writes it; restarting the server does not help |

After `no_answer`, send exactly the same request again with the number the
command printed:

```sh
seogo call wiki_page_update --request-id <request_id> --json - < request.json
```

It is never written twice: you get the first answer, or it is written now.
This also works after the server was restarted, and without a server. Do not
send it with a new number, and do not use `--direct` without the number.

## stdio servers

A stdio server (`seogo serve`) does the same as `seogo call`: it looks for the
HTTP server of the workspace at every tool call and hands the call to it, so
either may start or stop at any time. Without one it does the work itself. The
rules of the table above hold; the answers are the tool's (`no_answer`,
`server_refused`) and the hint of `no_answer` names the `request_id` to send the
same call again with.

- A write waits 50 seconds for its answer (many clients give up after 60), a
  read 20. A read without an answer comes from the files, and so do all reads
  of the next minute.
- A dry run without an answer is the error `no_answer` too, and says that nothing was written.
- A write larger than 4 MiB is refused while an HTTP server runs. Make it smaller, or send it with
  a stdio server started with `--direct`.
- `seogo serve --direct` never asks the HTTP server.

## 3. Memory entries that could not be written: the pending queue

`seogo memory add` first runs every check: the secret patterns, the owner,
the tags and duplicates. An entry that fails a check is refused with exit
code 1, as before, and is never queued.

If every check passes but the write fails, the entry is saved as one file in
`.seogo/local/pending/`. This happens when:

- another process writes, or the owner's memory lock stays busy, for longer than `--lock-wait` seconds
  (default 30);
- the write fails with an I/O error;
- a running server gives no answer (it gets `--lock-wait` seconds, at least
  10). The entry keeps the number of the request, so it is not added twice if
  the server wrote it after all;
- a running server does not take it (an earlier version, another token). The
  `error` in the answer says why. It is not queued when the server uses
  another config file (`--config`): the queue is written by the server's;
- the state folder cannot be written, so the request number cannot be recorded.

An error about permissions (the room, its token, an approval) is never queued.

When an entry is queued, the command prints `{"queued": true, ...}` and exits
with code **2**.

| Command | What it does |
|---|---|
| `seogo memory add ... --lock-wait 5` | gives up on the lock after 5 seconds instead of 30 |
| `seogo memory add ... --direct` | writes without asking a running server |
| `seogo memory add ... --no-queue` | fails instead of queuing (the old behaviour) |
| `seogo memory pending` | lists the waiting entries and changes nothing |
| `seogo memory pending --apply` | writes the waiting entries now |

Every server start also writes the waiting entries before it serves. Its
stderr shows how many were written.

How the queue applies entries:

- **No double writes.** Each queued entry keeps its date. Writing the same
  owner, date and text a second time is recognised as a duplicate, so a
  retry, or the same entry queued twice, adds one memory.
- **One process at a time.** Only one process applies the queue
  (`.seogo/local/pending.lock`). A second one skips the queue and reports
  `busy` after waiting at most a second. So does one that finds another
  process writing for 5 seconds.
- **Cleanup.** The file of an entry that was written, or found to be a
  duplicate, is removed.
- **Failures stay.** An entry that fails again stays in the queue. Its file
  counts `attempts` and keeps `last_error`. `seogo memory pending` shows
  both. A person decides what to do with it, for example when the owner was
  removed in the meantime.
- **Audit log.** A written entry goes into the audit log under its original
  room and actor, so `seogo commit` picks it up.
- **The same config file.** An entry queued with `--config` is written only by a
  process with that config file.
- **No room tokens.** Room tokens are not stored. The entry was authorized
  when it was queued.

## 4. `seogo doctor`

`seogo doctor` has seven items about outages and backups. It always shows them, also
without `.seogo/setup.toml` (the last four only in a git repository, `unpushed` only
when the branch has an upstream). (With a sqlite memory store, `memory export` says
what the next `seogo commit` adds to git, and names conflicts.)

| Item | Shows |
|---|---|
| `pending memory` | how many entries wait in the queue, and how many already failed when applied (`warn` when there are any) |
| `commit skipped` | the files `seogo commit` keeps leaving out because someone changed them after seogo wrote them, why, and the day it last happened (`warn`) |
| `incidents` | the timeouts and errors that clients reported for this workspace in the last 7 days, and the time of the last one (`info`) |
| `uncommitted` | how many files seogo changed that are not committed, and how long the oldest waits (`info`; `warn` from 2 days on) |
| `commit failed` | why the last commit of seogo failed, when, and how often since one worked (`warn`). Also for a commit that is part of `seogo sync` |
| `git locks` | lock files that a git that was ended left (`warn`). They stop every commit. seogo does not touch them: delete them when no git is running. Files `commit-index*` in `.seogo/local` are seogo's own, stop nothing (`info`) and go by themselves |
| `unpushed` | how many commits are not pushed, and how old the oldest is (`info`; `warn` from 2 days on). It compares with the remote branch as it was at the last fetch or push; the network is not used |

`uncommitted` and `unpushed` also have the numbers as `count` and `oldest_seconds`. `uncommitted` is
counted from the audit log; when the log is missing or was replaced, it says that
changes made before are not counted. A `held commit` item (`warn`) appears when a git hook
put other files in a commit of seogo; seogo does not push it
([DESIGN.md](DESIGN.md#211-git)).

`seogo commit` records the files it leaves out in
`.seogo/local/commit-state.json` under `skipped`, with the time each was
first and last left out. A file leaves the list once seogo commits it, or
once the other change is committed or reverted. Commit your change to the file, and
the next `seogo commit` takes what seogo writes to it after that.

### The runs of commit and sync

Each `seogo commit` and `seogo sync` leaves two lines in `.seogo/local/runs.jsonl` (not with `--dry-run`): `"state": "start"`
when it begins, and `"state": "end"` with the same `id` and its outcome. A start without an end means that the command was ended in the middle, or
still runs. The end has:

| Field | |
|---|---|
| `ok`, `ms` | whether it worked, and how long it took |
| `commits` | the commits it made, each with its id and the number of its `files`, also when a later step failed (e.g. `git fetch`). A rebase of the same sync gives them new ids. `index_from_head`: why git's index could not be copied for this commit, so that it was made from HEAD alone and git read every file of the repository (slow, not wrong) |
| `skipped`, `skipped_count` | the first 20 files left out, with why, and how many there were |
| `error` | when it failed, without passwords in addresses and lines that look like secrets |
| `rebase_conflicts`, `rebase_conflicts_count` | the first 20 files that git could not merge in a sync, and how many there were. Nothing was changed |
| `waiting_left` | when [answered writes](write-guarantees.md#writes-that-are-answered-first) could not be saved: how many are `left`, and the `error` of the first |
| `mirror` | of a sync with a mirror on this computer: `ok`, how many files were `left` and how many `differ`, and the `error`. The `ok` of the run is about the commits and the push |
| `push` | of a sync: whether it was to push too (`--push`). The start has it as well |
| `pushed`, `outgoing` | of a sync that came that far: the commits that are only on this computer |

A field that is missing is not known, e.g. `skipped` when the run failed before it looked for files. No texts of files are in it, except
what an error quotes. At 1 MB the file becomes `runs.1.jsonl`, in place of the one before. The daily
commit of a server (`[commit.schedule]`) is in the audit log instead, as `scheduled_commit`.

## Locks: what can block what

- **Writes.** Every write takes the workspace's writer lock
  `.seogo/local/write.lock`, whichever process does it: servers, `seogo call`,
  `memory add`, the queue, `memory upgrade`, `commit`, `sync`, `mirror`. A
  server holds it only while it writes, so a command waits only while another
  write, a commit or a sync runs, or when a server is stuck in the middle of a
  write. A server that is busy or stuck in any other call (for example
  `workspace_check`) holds no lock. The error of a wait in vain names the
  process. If it hangs for good, end it: the next one goes on by itself. See
  [write-guarantees.md](write-guarantees.md#one-writer-at-a-time).
- **Memory writes** also take the Markdown store's per-owner lock file
  `<memory dir>/.locks/<owner>.lock`, which earlier versions use alone; SQLite
  stores use SQLite's own write lock, which waits 5 seconds.
- **The server's presence lock.** A running server holds a shared presence
  lock on the memory store. It stops only `seogo migrate` and
  `seogo export`, never `memory add`.

## Suggested room instructions

> At session start call `workspace_ping`. If it or any later seogo call times
> out or fails, run `seogo log-incident --tool <tool> --room <room> --kind
> timeout|error`, then read the files instead (`seogo bundle <bundle>
> --room <room> --direct`, with the bundle the room prepares with). Do not retry the same call over and over. Write memories
> with `seogo memory add`. If it answers `queued` (exit code 2), the entry
> is kept and is written later. Do not add it again.
