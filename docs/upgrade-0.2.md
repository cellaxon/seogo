# Upgrading to 0.2

How to replace running 0.1.x HTTP servers with 0.2 on a computer, what the rooms
notice, how to check the result and how to go back. What changed is in
[CHANGELOG.md](../CHANGELOG.md#020-2026-12-22) (0.2.1:
[here](../CHANGELOG.md#021-2026-12-22)); the version rules are in
[compatibility.md](compatibility.md#mixed-versions).

The commands are for Windows, where `seogo setup --apply` (or `seogo service
install`) registered one Task Scheduler task per workspace that starts
`seogow.exe ... serve --http` at logon. On macOS and Linux install with
`install.sh` and restart the server the way you started it. The macOS files are
built without running the tests there.

## From 0.2.0 to 0.2.1

The same steps: install while the servers run, then restart them one at a
time (sections 1 to 4 below). Nothing in the workspace, the URL, the token or
the scheduled task changes.

- Wait until no write is running before you stop a server. 0.2.0 could spend
  minutes checking a write at low priority, long after the client timed out;
  a server stopped in that time rolls the write back when it starts again.
  Files in `.seogo/local/txn/` or a held lock mean a write is running.
  Do not delete lock files.
- After the restart `/health` shows `priority` (`normal`) on Windows. Reloads
  after an outside change read only the changed files.
- Add `[[wiki.areas]]` only when every computer that uses the workspace runs 0.2.1,
  with `min_seogo = "0.2.1"` in the same commit.
- To go back, remove those settings, install `v0.2.0` the same way and
  restart the servers.

## What changes for a running workspace

- **No data change.** 0.2 reads and writes the workspace files as 0.1.1
  does. The server URL, port and token stay the same, so client settings
  (`claude mcp add ...`, `orca bot tools add ...`) are not touched.
- **Ambiguous `node_get` is an error.** `node_get` with an `id` that matches
  several nodes (room `08` and team `08`) answers `isError: true` with code
  `ambiguous` and the candidates in `error.candidates`; before it was a
  successful `{"candidates": [...]}`. Agents call again with `type`.
- **Reads no longer wait for reloads.** Outside changes are applied in the
  background (at the latest about 30 s after they happen while calls keep
  coming); until then an answer says `snapshot_stale`. Writes and
  `workspace_check` still see the files as they are.
- **New per-computer files**, outside the workspace: the call log in
  `%APPDATA%\seogo\logs` (one JSON line per tool call: tool, time, size,
  argument names with sizes; never values, tokens or texts). It is kept for
  14 days and 50 MB.
- **New tools and commands**: `workspace_ping`, `seogo log-incident`,
  `seogo memory pending`, `seogo doctor` items `call log`, `watch`,
  `pending memory`, `commit skipped`, `incidents`, `AGENTS.md`.
- **Optional settings** (`[idle]` per computer, `memory.sqlite_sync`, `[agents]`):
  the defaults need no change. Do not add `memory.sqlite_sync` or `[agents]`
  to a shared workspace before every computer that uses it runs 0.2.0 (0.1.1
  refuses unknown keys); raise `min_seogo` to `"0.2.0"` in the same commit.
- Building from source needs Rust 1.100 or newer.

## 1. Before

```powershell
seogo --version                                    # seogo 0.1.1
Get-ScheduledTask -TaskName 'seogo-*' | Select-Object TaskName, State
seogo --workspace <folder> status                  # per workspace: pid, port
```

Write down the task names (`seogo-<folder>-<hash>`; the daily commit task
`seogo-commit-<folder>`, since 0.4.0 also with a hash, if any, is not a server and needs no restart) and
the port of each workspace. Pick a quiet moment: the restart cuts every room
of that workspace off for a few seconds.

## 2. Install

Install while the servers run. The installer renames the running
`seogo.exe`/`seogow.exe` to `*.old` and puts the new ones in place; the
running servers keep using the old copy until they restart, and the next
install removes the `.old` files.

```powershell
$env:SEOGO_VERSION = 'v0.2.1'
irm https://github.com/cellaxon/seogo/releases/download/v0.2.1/install.ps1 | iex
Remove-Item Env:SEOGO_VERSION
seogo --version                                    # seogo 0.2.1
```

The installer checks the zip against `SHA256SUMS` from the same release. To
check the installer itself first, download it and run
`gh attestation verify install.ps1 --repo cellaxon/seogo`.

## 3. Restart the servers, one at a time

`Stop-ScheduledTask` ends `seogow.exe`, and with it the server (it runs in
`seogow`'s job object). `Start-ScheduledTask` starts the new binary under
the same task, same port, same token. Do one workspace, check it, then the
next; start with the one fewer rooms depend on.

```powershell
$task = 'seogo-<folder>-<hash>'; $port = <port>; $ws = '<folder>'
Stop-ScheduledTask -TaskName $task
# wait until the port is free (normally at once)
while (Get-NetTCPConnection -State Listen -LocalPort $port -ErrorAction SilentlyContinue) { Start-Sleep -Milliseconds 200 }
Start-ScheduledTask -TaskName $task
# wait until the new server answers
while (-not (Get-NetTCPConnection -State Listen -LocalPort $port -ErrorAction SilentlyContinue)) { Start-Sleep -Milliseconds 200 }
seogo --workspace $ws status
```

If `Start-ScheduledTask` does not bring the port up within a few seconds,
run the server in a terminal to see its error:
`seogo --workspace $ws serve --http` (Ctrl+C ends it), fix it, then
`Start-ScheduledTask` again.

### What the rooms notice

- Between stop and start (normally 1 to 3 s; a workspace of about 430 nodes
  was answering again 1.4 s after its server was stopped) calls fail with a connection
  error. A call that was running when the server stopped fails the same way;
  a read can simply be repeated. A write that was cut off either finished
  or was rolled back by the transaction layer (the next server start
  recovers its journal); repeat it with `dry_run` first to see which.
- MCP sessions live in the server's memory, so they end with it: the new
  server answers a request with an old session id with HTTP 404 `Session not
  found`. A client that follows the MCP specification opens a new session on
  the next call by itself. A client that does not keeps failing until it reconnects (Claude
  Code: `/mcp`, then reconnect `seogo`; other clients: restart the session).
- Rooms whose `AGENTS.md` has the seogo outage rules (from
  [agents-md.md](agents-md.md)) handle the gap as a server outage: check
  with `workspace_ping`, queue memory with `seogo memory add` (entries go to
  `.seogo/local/pending/` when the server is busy) and record a failed call
  with `seogo log-incident`.

## 4. After: check each workspace

```powershell
seogo --workspace $ws status                       # running, the new pid and port
seogo --workspace $ws doctor                       # ok; see the items below
$t = (seogo --workspace $ws token) -replace '.*/mcp/', ''
(Invoke-RestMethod "http://127.0.0.1:$port/health/$t") | Select-Object version, ok, watch
```

- `/health/<token>`: `version` is `0.2.1`, `ok` is true, `priority` is
  `normal` (Windows), `watch.mode` is
  `watching` (or `checking every call` with a `fallback_reason` on a drive
  that cannot be watched; that works, only slower).
- `seogo doctor`: `watch` shows the watcher of the running server (with an
  older server it says "older seogo"); `call log` shows the folder and, after
  the first calls, no failed or slow calls that are not caused by the
  request; `pending memory` is empty.
- From one room: `workspace_ping`, then `context_bundle` (for example
  `{"name": "session", "id": "<room>", "mode": "toc"}`) answers as before.
- The call log (`%APPDATA%\seogo\logs\calls-<UTC date>.jsonl`) gets a line
  for each call with `"pid"` of the new server.
- `Get-ScheduledTask -TaskName 'seogo-*'` shows the server tasks `Running`,
  and no console window is open.

## Going back to 0.1.1

0.2 writes no new format into the workspace, so going back is installing
0.1.1 and restarting the servers. Per workspace:

1. Remove 0.2-only settings if you added any: `memory.sqlite_sync` and
   `[agents]` from the workspace (and `min_seogo` back to what it was),
   `[idle]` from the local config.
2. Stop the server: `Stop-ScheduledTask -TaskName $task`.
3. While 0.2 is still installed, write what it queued:
   - `seogo --workspace $ws memory pending --apply` writes the entries
     `seogo memory add` queued in `.seogo/local/pending/` (0.1.1 does not
     read that folder);
   - with the sqlite memory backend only: the stopped server may have left
     changes in `.locks/<db>.pending-*.jsonl`, which only a starting 0.2
     server writes. Run `$null | seogo --workspace $ws serve` (a stdio server
     that opens the store, writes them and ends because its input is
     closed); `seogo --workspace $ws doctor` then shows none left. A
     markdown memory store has nothing to do here.
4. Install 0.1.1 (once per computer) and start the server again:

   ```powershell
   $env:SEOGO_VERSION = 'v0.1.1'
   irm https://github.com/cellaxon/seogo/releases/download/v0.1.1/install.ps1 | iex
   Remove-Item Env:SEOGO_VERSION
   seogo --version                                 # seogo 0.1.1
   Start-ScheduledTask -TaskName $task
   seogo --workspace $ws status
   ```

5. Agents that were told to read `error.candidates` from an ambiguous
   `node_get` get `{"candidates": [...]}` again. The call log folder stays
   (0.1.1 does not write it); delete it if you do not want it.
