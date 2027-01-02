# Releasing seogo and replacing a running server

A checklist in three parts: [before a release](#1-before-a-release) (maintainers),
[replacing the version on a computer](#2-replace-the-version-on-a-pc) (everyone who runs a server),
and [going back](#3-go-back). It says what to run and what you should see. The reasons are
in the pages it links to.

**Replace a server at most once a day.** Every restart ends the sessions of all connected
agents. Collect changes and install them together, at a quiet time.

In the commands, `<workspace>` is the workspace folder, `<port>` its server port and
`v<new>` / `v<old>` are release tags.

## 1. Before a release

Run these in a clean checkout of `main`.

### Version and texts

- [ ] **What changed in settings and formats?** List the new keys since the last release:

  ```sh
  git diff v<old> -- src/config.rs src/local.rs src/setup.rs src/setup | grep '^+ *pub [a-z_]*:'
  ```

  No output means no new key. Every key it prints belongs in
  [compatibility.md](compatibility.md#mixed-versions), "Added after ...", with the file it goes in
  and whether that file is shared. New tool arguments go there too.
- [ ] **Format versions.** A change of `schema_version`, `seogo-memory/1`, `seogo-pc/1` or the files under
  `.seogo/local/` needs a line in compatibility.md that says how an older version reads it, and
  whether going back needs a step. When an older version cannot read what `seogo init` or this
  version writes, raise `OLDEST_SEOGO` in `src/setup.rs` to the first one that can: it is the
  `min_seogo` of new folders. Do not raise it otherwise.
- [ ] **`min_seogo`.** Versions up to 0.2.1 name only the unknown key; later ones also name the version
  the workspace needs ([details](compatibility.md#mixed-versions)). The release notes must say
  which settings to add only after every computer has the new version, with `min_seogo` raised in the
  same commit. Do not raise it for a release that adds no setting you use.
- [ ] **Version number.** By the [version rules](compatibility.md), a break needs a new minor version.
  Set it in `Cargo.toml`, let `cargo check` update `Cargo.lock`, and turn `## Unreleased` in
  `CHANGELOG.md` into `## <new> (<date>)`. Then:

  ```sh
  cargo run --locked -- --version      # seogo <new>
  ```

- [ ] **The notices of the libraries.** With the newest stable Rust: `python scripts/licenses.py`, and commit `THIRD-PARTY-LICENSES.txt` when it
  changed. CI sees whether the libraries fit `Cargo.lock`, but not that the part about the standard library is from an older Rust.

- [ ] **The CHANGELOG says what a person must do**, for example "restart the servers with this
  version", and names what cannot be undone.

### Checks and tests

| Run | Expected |
|---|---|
| `gh pr checks <number>` for the last pull request | every check `pass` |
| `cargo fmt --all --check` | no output |
| `cargo clippy --locked --all-targets -- -D warnings` | ends without a warning |
| `sh scripts/test-systemd.sh <seogo for Linux>` on a Linux with systemd for the user (WSL has it) | `all ok`; only what it made is removed |
| `cargo test --locked` on Windows | every `test result: ok`, 0 failed |
| `./scripts/test-linux.ps1` (or `cargo test --locked` on Linux) | the same, then `linux container tests ok` |
| `python scripts/leakcheck.py` and `python scripts/leakcheck.py --history` | `0 finding(s)` |
| `cargo build --locked --release`, then `./scripts/test-install.ps1` or `scripts/test-install.sh` | `installer test ok` |

Run the Windows and the Linux suite one after the other: some tests have time limits.

### On a copy of a real workspace

The fixtures are small. Try the new build once on a copy of a workspace that people use,
never on the workspace itself. [CONTRIBUTING.md](../CONTRIBUTING.md#measuring-writes) says
how to set the copy apart (no git remote, its own port, token files and `SEOGO_*` folders).

`<old build>` is the released program, `<new build>` is `target/release/seogo`.

- [ ] Both builds load it: `<build> --workspace <copy> check` prints `"ok": true`, and the new
  build reports no error or warning that the old one does not.
- [ ] A bundle is the same, unless the CHANGELOG says otherwise. Save the output of
  `<build> --workspace <copy> bundle <bundle> --room <room> --direct` of both builds and
  compare the files.
- [ ] Rehearse sections 2 and 3 on the copy, from the old build to the new one and back.
- [ ] Measure writes with `scripts/bench_writes.py`: the old build, the new, the new, the old,
  with the copy put back in between. The script sends no room token: in the copy, use a
  room that `[[permissions.rooms]]` does not list and give the default role `memory` and `wiki`. The medians of the two builds should differ no more than two
  runs of the same build do. `0` in the column `failed`. The script ends with exit code 1 when more than 5% of the
  requests failed or took over a second; on a slow or busy disk the old build may do so too.

### Release

- [ ] Tag and push as in [CONTRIBUTING.md](../CONTRIBUTING.md#releases-maintainers), which also
  has the steps after the release workflow.

## <a id="2-replace-the-version-on-a-pc"></a>2. Replace the version on a computer

From 0.4.0 or 0.3.x to 0.5.0 or newer, `seogo update` does this section, and so does the installer when it finds a seogo:

- [ ] `seogo update` (`--to v<new>` for a fixed version; `--from <folder>` with the archive and its `SHA256SUMS` for a computer without
  internet). Look at the plan, then say yes. An agent shows the plan and runs the command under `next` after the yes of the person.
  It can take some minutes. When the command is ended before that (a time limit, a closed window), the work goes on, and `seogo update` shows it;
  the plan says when that is not so. A service manager that ends all it started (a cgroup of systemd) ends the work too: call it again.
- [ ] A task of Windows that is turned off is not started and stays as it is; the plan names it.
- [ ] It says at the end which agent programs need a new chat, which servers it left alone, and what to tell the rooms.

| It says | What to do |
|---|---|
| a server started by hand, or a stdio server, is `left alone` | restart it yourself; it still has the old version |
| `PROBLEM`, `problems` | nothing was changed. Correct what it names and call it again |
| `was not kept` | a server did not start with the new version, and everything runs with the old one again |
| `told to end`, `may be off` | a server did not end in time, or does not answer. Look with `seogo status`, and run the command that it names |
| it says that the update hangs | the process that works has written nothing for two minutes: end it as the message says, and call it again |
| it was cut off, or the window was closed | call it again. When `seogo` itself is not there, use the full path that it showed at its start, or the installer |

The plan also says whether it was checked who built the program (`origin`; `not checked` without `gh`, and for `--from`), and when it would end with the
window that runs it (`notes`).

What it keeps: the version before, in `<state folder>/programs/`, for `seogo update --back`. It never removes a setting, and it goes back only to 0.4.0 or
newer once a server has started. What it does by itself is described below, for the cases where you do it by hand: a version before 0.3.0, macOS, another
service manager.

### Why everything changes together

The command line and stdio servers hand their writes to the HTTP server, and they do that only
with a server that can prove itself (0.3.0 and later). While the versions are mixed:

| Mix | What happens |
|---|---|
| new command, HTTP server of 0.2.1 or earlier | `seogo call` writes end with `server_refused`; `seogo memory add` queues the entry (exit code 2); `seogo status` says `"running":false` although the server runs |
| new stdio server, HTTP server of 0.2.1 or earlier | writes end with `server_refused` |
| stdio server of 0.2.1 or earlier, new HTTP server | it writes by itself, next to the server, without the [rules that came later](write-guarantees.md#one-writer-at-a-time) |

Nothing is lost in any of these, but rooms cannot write normally. So plan the install and the
restart as one short step: **keep the old program, look, install, stop the old processes,
start the server, check, reconnect the agents.** If several workspaces have a server on this computer,
the install is done once and the rest per workspace.

### Keep the old program

Windows (PowerShell):

```powershell
$bin = "$env:LOCALAPPDATA\Programs\seogo\bin"
$keep = "$env:LOCALAPPDATA\Programs\seogo\keep-$((seogo --version) -replace '^seogo ', '')"
New-Item -ItemType Directory -Force $keep | Out-Null
Copy-Item "$bin\seogo.exe", "$bin\seogow.exe" $keep
& "$keep\seogo.exe" --version                      # seogo <old>
```

macOS and Linux (the macOS files are built, not tested: try the new one on a copy of the workspace first):

```sh
cp ~/.local/bin/seogo ~/.local/bin/seogo-old
seogo-old --version                                # seogo <old>
```

Do not count on the `*.old` files the Windows installer leaves: the next install removes them.

### Look first

- [ ] **The server that runs now.** Use the old program; after the install, the new one does not talk to
  a server of 0.2.1 or earlier.

  ```sh
  seogo --workspace <workspace> status             # "ok":true, "version", "pid"
  ```

- [ ] **The memory queue is empty.**

  ```sh
  seogo --workspace <workspace> memory pending     # "pending": 0
  ```

  If entries wait, `seogo --workspace <workspace> memory pending --apply` writes them now. One with
  a `last_error` that stays needs a person: see
  [the pending queue](server-outage.md#3-memory-entries-that-could-not-be-written-the-pending-queue).
- [ ] **No write is running.** Ask the rooms to pause, and do not start during a scheduled
  `seogo commit` or `seogo sync`. No command answers this for sure; look at two places:

  ```powershell
  @(Get-ChildItem <workspace>\.seogo\local\txn -ErrorAction Ignore).Count      # 0
  Get-Content (Get-ChildItem $env:APPDATA\seogo\logs\calls-*.jsonl | Select-Object -Last 1) -Tail 5
  ```

  ```sh
  ls <workspace>/.seogo/local/txn 2>/dev/null | wc -l                          # 0
  tail -n 5 "$(ls ~/.local/state/seogo/logs/calls-*.jsonl | tail -1)"          # macOS: ~/Library/Logs/seogo
  ```

  The last calls (lines with `"tool"`) in the call log should be from before the pause (`ts` is UTC). If a write is
  cut off after all, files are not left half written: the next start
  [rolls it back or keeps it whole](write-guarantees.md). Never delete lock files.

### Install, stop, start

- [ ] **Install** the new version with a fixed tag, not `latest`, as in the
  [upgrade guide](upgrade-0.2.md#2-install) (macOS and Linux:
  `sh install.sh --version v<new>`). The running server keeps the old program until it restarts.
  `seogo --version` prints `seogo <new>`.
- [ ] **Stop the old HTTP server and start the new one.**
  - Windows with the logon task: the commands are in
    [restart the servers](upgrade-0.2.md#3-restart-the-servers-one-at-a-time).
  - Linux with the systemd unit of `seogo setup` or `seogo service install`:
    `systemctl --user restart <unit>`.
  - By hand: Ctrl+C (or `kill -TERM <pid>`) in place of the old one, then
    `seogo --workspace <workspace> serve --http`.

  If the old server still runs, the new one ends with `a seogo server is already running for
  <workspace>`. At its start the server writes entries that were queued meanwhile and says so:
  `pending memory entries: 1 written, 0 already there, 0 failed, 0 left`.
- [ ] **End old stdio servers.** The agent client starts them, so restart the client or its
  session. Find what is left:

  ```powershell
  Get-Process seogo, seogow -ErrorAction Ignore | Sort-Object StartTime | Format-Table Id, Name, StartTime
  ```

  ```sh
  ls -l /proc/[0-9]*/exe 2>/dev/null | grep 'seogo (deleted)'     # Linux: programs that were replaced
  ```

  Expected: every start time is after the install; on Linux, no line.

### Check

| Run, per workspace | Expected |
|---|---|
| `seogo --workspace <workspace> status` | exit code 0, `"ok":true`, `"version"` is the new one, a new `"pid"` |
| `seogo --workspace <workspace> call workspace_ping` | `"ok":true` and the new version in `"seogo"` |
| `seogo --workspace <workspace> check` | `"ok": true` |
| `seogo --workspace <workspace> doctor` | no item with `error`; `watch` is `ok`; `pending memory` is `no memory entries waiting` |
| `seogo --workspace <workspace> memory pending` | `"pending": 0` |
| `seogo --workspace <workspace> commit --dry-run` | `"ok": true` and only files you expect |

After the first write of a room, the last call log line of that write has `"ok":true`,
`"wrote":true`, `"transport":"http"` and the new version in `"seogo"`. A write with `"transport":"stdio"`
while the HTTP server runs comes from an old stdio server, or one started with `--direct`.

### Reconnect the agents

The new server does not know the old MCP sessions. A client that follows the MCP specification
opens a new one by itself; others fail until they reconnect
([what the rooms notice](upgrade-0.2.md#what-the-rooms-notice)). Tell every room:

> The seogo server was restarted with version `<new>`. Reconnect the `seogo` MCP server (in Claude
> Code: `/mcp`, then reconnect) or start a new session, then call `workspace_ping`. If a write got no answer
> and its error names a `request_id`, send the same request again with that number. If it has no
> number, read the target first.

New tools and arguments are seen only after reconnecting.

## 3. Go back

After `seogo update`, to 0.4.0 or newer: `seogo update --back`. It asks the version before whether it can read every folder first,
and names the setting that it does not know (step 1 below). Writes that were answered are saved by the way. The rest of this section is for going back by hand.

Going back is the same replacement with the old version, with one difference: **settings go back
first.** An older version refuses unknown keys, so with a new key left in place its server does
not start.

1. [ ] **Remove the settings the old version does not know**, while the new version still runs.
   [compatibility.md](compatibility.md#mixed-versions) lists them by version. First the shared files
   (`seogo.toml`, `.seogo/setup.toml` with `min_seogo` back to its earlier value; commit them and share them with the
   other computers), then the local config of this computer, `<config dir>/workspaces/<folder>-<hash>.toml`.
2. [ ] **Ask the old program whether it can read the result.** It only reads, so the server may keep running:

   ```sh
   <kept old seogo> --workspace <workspace> check          # "ok": true
   ```

   `unknown field` names the key that is still there.
3. [ ] **Ask the rooms to pause their writes, then finish what the new version started**, while it is still installed:
   - `seogo --workspace <workspace> memory pending --apply` ends with `"left": 0`;
   - `.seogo/local/txn` is empty. An unfinished rollback in it makes 0.2.1 refuse every node, wiki and resource write
     and `seogo commit`; `seogo doctor` names the file to close, and the next node or wiki write or server start of the new
     version finishes it;
   - no commit is held back. 0.2.1 does not know `.seogo/local/held-commits.json` and pushes such commits. If the file is
     there and its `commits` are not empty, run `seogo --workspace <workspace> sync` with the new version, without `--push`
     (it takes in what is new on the remote; `--dry-run` does not look at these commits). An answer with
     `"ok": true` and without `held_commits` is fine, also when the file keeps an entry; otherwise a person looks at the commits first.

   Details: [going back from 0.3.0 to 0.2.1](compatibility.md#going-back-from-030-to-021). From 0.4.0 with `[accept]`, do
   [section 4](#4-writes-that-are-saved-later) before this step; until then `.seogo/local/txn` holds the folder `accept-log`.
4. [ ] **Stop** the HTTP server and the stdio servers, as in section 2. Then **look into `.seogo/local/txn` once more**,
   because a write may have come in meanwhile. If it is not empty, start the server of the new version again, which
   finishes the rollback, and stop it.
5. [ ] **sqlite memory store only:** a server that was ended hard may leave changes that are not in the
   database yet; `seogo --workspace <workspace> doctor` then shows a `memory sync` warning. Before you install the
   old version, start the new one once with closed input:

   ```powershell
   $null | seogo --workspace <workspace> serve
   ```

   ```sh
   seogo --workspace <workspace> serve < /dev/null
   ```

   It prints `memory sync: wrote <n> pending memory change(s)`, then `connection closed: initialize request`
   with exit code 1, which is normal here. The warning is gone. Versions up to 0.2.1 do not keep the
   [export folder](DESIGN.md#sqlite-and-git-the-export-folder) up to date, so memory written after going back is
   not in git until you upgrade again.
6. [ ] **Install the old version** (`v<old>`), or without a network copy the kept program back over the
   installed one after everything has stopped. `seogo --version` prints `seogo <old>`.
7. [ ] **Start the server, run the checks of section 2 and reconnect the agents.** `status` shows the old version.
   With 0.2.1 or earlier, tell the rooms also: do not send a `request_id`; that version answers `unknown
   field`. For a write that got no answer, read the target first.

Files written by the new version stay as they are, unless its CHANGELOG says otherwise. The folder
of request numbers in the state folder can stay too.

## 4. Writes that are saved later

Only where this computer's local config says `[accept] mode = "async"`
([write-guarantees.md](write-guarantees.md#writes-that-are-answered-first)). In sections 2 and 3, before "stop":

- run `seogo flush`. It must end with exit code 0 and `left: 0`. A newer or equal version also saves by itself what
  is left when it starts; this step shows a problem while the old version still runs. If it says that answered writes are
  missing, connect the drive of the accept log; `--accept-loss` is only for a log that is gone for good;
- before going back to a version without `seogo flush` (0.3.1 and earlier), run `seogo flush --stop` instead. With
  another exit code than 0 do not go back: the error names the writes that are not in the files. The answer must also say
  `conflicts: 0`; if not, settle them with `write_resolve` first, for they are not in the files either and the exit code is 0 all the same.
  Then remove `[accept]`, and `on_conflict` in `[hooks]`, from the local config
  ([the order](compatibility.md#going-back-from-040-to-031)).

If `--stop` was forgotten, an older version refuses to change files and to commit and names the folder of the waiting writes; it
does not refuse memory writes. Do not delete that folder: start the newer version again and run the command.
