<!-- find -->
`{command} agent installed --json` lists the agents of this computer. Take the first of these that is in it: {agents}, as `--agent <id>`. Do not ask it whether it can: that shows with the first picture. None of them is there: the next point.
<!-- hand-over -->
**Hand it over.** Run this in your own folder, where this chat began, not in the folder of the pictures and not in a project of the user:

`{command} orchestration worker-start --environment local --agent {agent} --worktree current --task-title "Pictures" --spec-file "{file}"`

It starts that agent once, with this file as its task. Add nothing to it. When the command fails (`agent_readiness`: not there, or nobody is signed in), do not start it again: that is `--why unavailable`.
<!-- wait -->
**Wait for it** in this turn: `{command} orchestration check --wait --timeout-ms 90000 --json`, and once more when nothing came. Its report comes as `worker_done`. Nothing after both: `--why slow`. When the report has come into this chat already, do not wait.
