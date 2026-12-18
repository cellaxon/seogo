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
   [hooks]
   on_commit = ["notify-send", "seogo commit done"]   # optional; result JSON in $SEOGO_COMMIT_RESULT
   ```

   The result goes to the audit log (`tool = "scheduled_commit"`). A run missed
   by more than `window_minutes` (default 120) while the server was down is skipped.

2. Windows Task Scheduler: [adapters/os-scheduler/windows-task.ps1](../../adapters/os-scheduler/windows-task.ps1)
3. cron: [adapters/os-scheduler/crontab.txt](../../adapters/os-scheduler/crontab.txt)
4. launchd: [adapters/os-scheduler/launchd.plist](../../adapters/os-scheduler/launchd.plist)
5. A client's own automation (for example [Orca](orca.md)).

`[hooks] on_change` runs after every successful write tool (summary JSON in
`$SEOGO_CHANGE`). Hooks are argv lists, never run through a shell, and are off
unless set.
