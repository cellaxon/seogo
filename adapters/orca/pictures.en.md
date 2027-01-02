<!-- find -->
`{command} agent installed --environment local --json` lists the agents of this computer. Take the first of these that is in it: {agents}, as `--agent <id>`. Do not ask it whether it can: that shows with the first picture. None of them is there: the next point.
<!-- other -->
First look whether one of these is installed: {agents} (`{command} agent installed --environment local --json`). None is: leave this out, and say nothing of it.
<!-- hand-over -->
**Hand it over.** Run this in your own folder, where this chat began, not in the folder of the pictures and not in a project of the user:

`{command} orchestration worker-start --environment local --agent {agent} --worktree current --task-title "Pictures" --spec-file "{file}"`

It starts that agent once, with this file as its task. Add nothing to it, and keep the `dispatchId` of the answer. When the command fails (`agent_readiness`: not there, or nobody is signed in), do not start it again: that is `--why unavailable`.
<!-- wait -->
**Wait for it** in this turn: `{command} orchestration check --environment local --wait --types "worker_done,escalation" --timeout-ms 90000 --json`. Its report is the `worker_done` with the `dispatchId` of this request. Anything else, like the report of an earlier request or a message of somebody else, is not the answer: wait again. Three minutes in all without its report: `--why slow`. When the report has come into this chat already, do not wait.
<!-- stop -->
**Nobody waits any more for the agent that was asked, so stop it** if it was started and has not reported: `{command} orchestration worker-stop --environment local --dispatch <dispatchId>`. (The id is not known any more: `{command} orchestration worker-list --environment local --json`, only the one of that agent that is `live` and that you started for these pictures.) When that does not work, tell the user that it may still be at work.
