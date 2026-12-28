# Daily commit

`seogo commit` commits only the files seogo itself wrote since the last run,
skips files someone edited afterwards, refuses during a merge, rebase or on a
detached HEAD, and never pushes. Run it once a day with one of these (pick
exactly one, so it does not run twice):

1. Built-in (the HTTP server runs it):

   ```toml
   [commit.schedule]
   enabled = true
   at = "23:30"
   utc_offset_hours = 9      # optional; default settings.utc_offset_hours
   ```

   A running server notices a change of these lines within a minute (0.3.1 and older: after a restart).

   A notification afterwards is a per-computer hook. It goes in the local config
   (path shown by `seogo check` as `local_config`), never in the workspace:

   ```toml
   [hooks]
   on_commit = ["notify-send", "seogo commit done"]   # result JSON in $SEOGO_COMMIT_RESULT
   ```

   The server reads `[hooks]` only when it starts: restart it after a change here.

   The result goes to the audit log (`tool = "scheduled_commit"`). A run missed
   by more than `window_minutes` (default 120) while the server was down is skipped.

2. Windows Task Scheduler: [adapters/os-scheduler/windows-task.ps1](../../adapters/os-scheduler/windows-task.ps1)
3. cron: [adapters/os-scheduler/crontab.txt](../../adapters/os-scheduler/crontab.txt)
4. launchd: [adapters/os-scheduler/launchd.plist](../../adapters/os-scheduler/launchd.plist)
5. In Orca only: `seogo setup --nightly commit` makes an automation for a [connected](../config.md#connections) bot; see [Orca](orca.md#daily-commit).

## Push from a chat

An agent that pushes for its user shows first what goes where. `seogo sync` commits, fetches and checks as always, and its
answer has a `push_plan`: every address the push goes to, the number of commits, the newest 20 and a code. Names, passwords and tokens
in an address are left out, and so is the title of a commit that looks like a secret: look at such a commit before a push. After a yes,
`seogo sync --push --plan <code>` pushes exactly those. What was written since then stays on this computer with a `push_plan` of its own,
and when the remote has new commits nothing is pushed and the new plan comes back. The code says that the push is the one that was
shown, not that a person agreed. `--yes` is for jobs that run with nobody to ask.

## Nightly backup: commit and push

`seogo commit` never pushes. To have a copy on the remote every night, run
these two from the OS scheduler, in this order:

```sh
seogo --workspace /path/to/workspace commit
seogo --workspace /path/to/workspace sync --push --yes
```

`--yes` confirms the push in advance. seogo never forces a push, and never
commits, stashes or changes files it did not write. What goes to the remote are commits of
seogo with only the files it meant to commit, and commits a person made; the pushed commit has
passed `seogo check` by itself. When that is not certain nothing is pushed. The
second command prints a JSON report and ends with:

| Exit code | When |
|---|---|
| 0 | Everything that was committed when the check began is on the remote. Files with uncommitted changes that seogo does not commit, new files too, are listed under `dirty` and in `warnings`; they are **not** in the backup |
| 1, with a report in which `ok` is `false` | Not pushed; `message` says why: the remote has new commits and there are uncommitted changes (`dirty`), a conflict (`conflicts`), a failed check (`check`, `commit_check`, `new_errors`), a merge, cherry-pick or revert in progress (`in_progress`), seogo's own changes could not be committed, a commit a git hook added files to (`held_commits`), or a push that failed (`push.error`) |
| 1, with a report in which `ok` is `true` | The commits are done and the push too, but the [mirror](../config.md#seogosetuptoml) of the files that are not in git is not complete: `mirror.error` and `warnings` say why. `seogo mirror` runs it again |
| 1, with only an error on standard error | It did not get that far: no network, no upstream branch, a rebase in progress, a lock held for 30 seconds, another sync that does not end, a `seogo.toml` that cannot be read |

`seogo commit` ends with 1 too when a hook added files to its commit, or when it cannot commit. Run the
second command also then: it does not push such a commit.

Nothing is lost when it fails: the commits stay on this computer and go out with the
next run that succeeds. A commit with files a hook added waits until a person has looked at it:
take the files out of it (`git commit --amend`, or a rebase), or run `git push` if it is right, and
correct the hook. So that a job that keeps failing is noticed, `seogo doctor` shows
how many changes are not committed and not pushed (`uncommitted`, `unpushed`) and warns when
the oldest is 2 days old.

`[hooks] on_change` (local config too) runs after every successful write tool
(summary JSON in `$SEOGO_CHANGE`). Hooks are argv lists, never run through a
shell, and are off unless set. A `[hooks]` table in the workspace config is
ignored with a warning: a `git pull` must never add a command this computer runs.

To record the choice for every computer, put it in `.seogo/setup.toml`
(`[schedule] commit_at`, `runner = "server" | "os" | "command"`); `seogo doctor`
checks it and `seogo setup --apply` registers it.

## What a person reads the next day: `seogo summary`

```sh
seogo --workspace /path/to/workspace summary               # the last 24 hours
seogo --workspace /path/to/workspace summary --days 7      # a week
seogo --workspace /path/to/workspace summary --date 2026-01-05 --lang ko
```

Run it as the last step of the nightly job, **also when the commit or the sync failed**, and post its text as it is. It
begins with what someone should look at. "Nothing to look at" is there only when everything could be read; otherwise the first line says
what is not known.

| `code` | When |
|---|---|
| `commit_failed`, `sync_failed` | a run failed, with the error, how often, and when it worked again. A failed `sync --push` worked again only when a later sync pushed, or had nothing left to push |
| `commit_unfinished`, `sync_unfinished` | a run began more than an hour ago and did not end: it was stopped |
| `commit_running`, `sync_running` | a run began less than an hour ago and has not ended: it still runs, or it was stopped |
| `waiting` | [answered writes](../write-guarantees.md#writes-that-are-answered-first) are not in the files although they should be: the oldest waits longer than `max_delay_minutes`, or no server is there that will save them. Nothing is lost; `seogo doctor` says why |
| `kept_aside` | answered writes were kept aside because someone else changed the same lines, until `write_resolve` settles them |
| `skipped_suspect` | a file is left out of the commits, probably by mistake: seogo writes it itself (the wiki index and log), or only its line ends differ from what seogo wrote |
| `skipped` | files left out because they were changed outside seogo |
| `kept_out` | files that are not to go into git (`local_only = true`), but no rule excludes them |
| `mirror_failed` | the last run of the mirror left files or could not reach its folder, with the error |
| `mirror_differ` | files that differ here and in the mirror; none is overwritten |
| `receive_refused` | what other computers push does not [come into this folder](../config.md#receiving-from-other-pcs), since when and why |
| `receive_stopped` | the folder is only partly at the newer commit of another computer, and nothing is written until a person has settled it: `seogo doctor` says how |
| `receive_theirs` | files that somebody changed here while newer ones came; theirs were left |
| `not_committed` | other files that wait for a commit for more than a day |
| `not_pushed` | commits that are only on this computer. A job that only commits has this every day: use `seogo sync --push --yes` |
| `no_upstream` | the repository has a remote, but the branch is not connected to it, so nothing is pushed |
| `detached` | no branch is checked out, so nothing can be committed or pushed |
| `check_errors`, `check_warnings` | what the check of the workspace found, with the first of them (`first`) |
| `server_token`, `room_token`, `pending_memory`, `autostart`, `server_off` | what `seogo doctor --fix` can put right on this computer |

What came from other computers is in `received` (`null`: nothing): the numbers of `commits` and `files`, the `first` names, files that are out of git and
still here (`left`), and whether the server has to be started again (`restart`).

Then come the writes of each room, new and changed pages, memory entries, answered writes that are saved soon, commits, what is not committed and not pushed **now**
(also with `--date`), and writes that failed or took 10 seconds or longer. It also says what a check of the workspace finds now (`check`): the running server
is asked for it. When it does not answer within a few seconds, the last result it kept is shown, with its time. Without a server there is no check (`why`: `no_server`),
nor with one of another version or token (`refused`). `fixable` counts what
[`seogo doctor --fix`](../config.md#seogo-doctor-in-plain-words-and-what-it-can-fix) can put right.

- **It names nothing private.** What the check says about [private memory](../config.md#private-memory) is only counted (`private` beside `first`); `seogo check` on that computer shows
  it. Any other text that names a private owner or a file of theirs, such as the error of a sync, is `(private)`. The same holds for `.seogo/local/check-last.json`.
- `--format json` gives the same as codes and numbers. Each entry of `attention` has a `code` and a `count`. Later versions may add codes and
  fields: pass over those you do not know. The exit code is 0 whenever there is a summary (with `--needs-look` see below); look at `attention` and `unknown` for problems.
- What cannot be read is under "Not known" (`unknown`, see the table below). A value named there is `null`, or has only a part of what there is.
- Some values are `null` and not in `unknown`, because it is known why, and a warning every day would help nobody: `commits` and
  `uncommitted` when `repository` is `false`; `push.upstream`, with the reason in `push.why` (`no_repository`, `no_remote`, `no_upstream`,
  `detached`); `failures` and `slow`, with the reason in `calls.why`: `off` (`SEOGO_LOG=off`), or `not_logged` (nothing but `memory_add` was
  written, and `seogo memory add` leaves no call log without a server).
- The last 24 hours fit a job that runs at the same time every day. For one that does not, make the summary after midnight with
  `--date` of the day before.
- With `[accept] mode = "async"` a write is in the audit log when it is saved, and counts for the time of its answer. Those that wait
  count too, so that a write that is saved after the summary is in the one of its day. How many they are now is in `waiting`
  (`writes`, `oldest`, `late`). A slow write is one whose answer took long, not its saving.
- It counts what was written on this computer, by its audit log; only the commits are also those pulled from other computers. Failed commits are known from the
  [notes of their runs](../server-outage.md#the-runs-of-commit-and-sync), failed writes from the
  [call log](../config.md#call-log-per-pc), which has the calls of servers in the last 14 days.
- It changes nothing, takes no lock and needs no server. (Opening an SQLite memory store takes in entry files that git brought, as
  every command does that reads it.) Usually it takes a second or two. All git commands together get at most 2 and
  a half minutes on a disk that is busy; what is missing then is under "Not known".
- **Language:** `--lang en` or `ko`, else the environment variable `SEOGO_LANG`, else the language of the folder, as `seogo init` and `seogo setup` find it. The sentences are in `locales/`; a new
  language is one more file. Errors of git stay as they are.

### Once a week: what somebody should look at

```sh
seogo --workspace /path/to/workspace summary --days 7 --needs-look
```

This says only what somebody should look at, in a few lines: what is not committed for a day or not pushed, commits and syncs that failed and did not work since, answered writes that wait or were
kept aside, errors of the check, and how many memories are out of date or there twice. Without a server it checks the folder itself. The exit code is for the job that runs it:

| Exit code | When |
|---|---|
| 0 | there is something to look at, **or it cannot be told**: a check that does not work is not to be as quiet as a good week |
| 3 | nothing: one line says so |

- A folder in which nobody wrote yet, new or just cloned, has nothing to look at. When something shows that writes were made on this computer (a `seogo commit` that saw them, answered writes, locks of
  memories) and their log is gone or cannot be read, that is something to look at.
- Warnings of the check alone are no reason to look, as some are there on purpose. They are named beside something else, and counted with it.
- What `seogo doctor` says about this computer (the server, its start at login, tokens) is not in it, nor are the lists of what was written.
- It names no text of a memory. Those of [private owners](../config.md#private-memory) are left out, also in the number.
- `--format json` has `needs_look`, `count`, `attention` and `unknown`.

**In Orca** `seogo setup --weekly on` shows the plan for a connected bot, and the command that `next` names makes the job ([more](../config.md#connections)). The command above is its precheck: Orca starts an agent only when it ends with 0.
A seogo that Orca does not find, or an older one, ends otherwise, and then nothing is said; `orca automations runs --id <id>` shows such a week as skipped.

**In any other program** seogo makes nothing. Let its scheduler, or that of the system, run the command every week, and go on only when it ends with 0. With cron, Mondays at 9:

```
0 9 * * 1 seogo --workspace /path/to/workspace summary --days 7 --needs-look > "$HOME/seogo-week.md" && <what shows you the file, or starts your agent>
```

With the Task Scheduler of Windows, let a weekly task run a script like this:

```powershell
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$text = seogo --workspace "<folder>" summary --days 7 --needs-look
if ($LASTEXITCODE -ne 3) { $text | Set-Content -Encoding UTF8 "$HOME\seogo-week.md"; Invoke-Item "$HOME\seogo-week.md" }
```

### What is not known

Each entry of `unknown` has `what`, `why` and `detail` (a sentence in English); some also have `time` or `count`.

| `what` | Values that are not known | `why`, besides `error` (only `detail` says it) |
|---|---|---|
| `audit` | `writes`, `pages`, `memory`, `other` | `no_audit_log`: this computer has none, and something shows that writes were made here |
| `memory` | `memory`, of an SQLite store | |
| `waiting` | `waiting`: the log of answered writes cannot be read, or has damaged lines | |
| `kept_aside` | `kept_aside` | |
| `runs` | failed commits and syncs in `attention` | `no_runs`: no run was noted yet. Someone who commits only with git has this every day, until `seogo commit` ran once. `noted_since`: only runs since `time` are noted |
| `commits` | `commits` | |
| `uncommitted` | `uncommitted` | `no_audit_log`; `log_replaced`: the audit log is another one than at the last commit, so only a part is counted |
| `push` | `push` | |
| `skipped` | `skipped` | `only_first_named`: a run left out `count` files, and only the first are named |
| `calls` | `calls`, `failures`, `slow` | `calls_since`: the call log goes back `count` days; `no_calls`: there were writes, but no call of this workspace is in the log (e.g. the server writes its log to another folder, or has it off) |
