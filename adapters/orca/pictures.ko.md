<!-- find -->
`{command} agent installed --json`이 이 컴퓨터의 에이전트를 보여 준다. 다음 가운데 거기 있는 첫 번째를 `--agent <id>`로 쓴다: {agents}. 그림을 만들 수 있는지 묻지 않는다. 첫 그림이 오면 안다. 하나도 없으면 다음 항목으로 간다.
<!-- hand-over -->
**맡긴다.** 이 명령은 이 채팅이 시작된 네 폴더에서 실행한다. 그림이 있는 폴더나 사용자의 프로젝트에서는 하지 않는다.

`{command} orchestration worker-start --environment local --agent {agent} --worktree current --task-title "Pictures" --spec-file "{file}"`

그 에이전트가 이 파일을 할 일로 받아 한 번 시작된다. 덧붙이는 말은 없다. 명령이 실패하면(`agent_readiness`: 없거나 로그인하지 않음) 다시 시작하지 않는다. 그때는 `--why unavailable`이다.
<!-- wait -->
**기다린다.** 이번 차례에서 `{command} orchestration check --wait --timeout-ms 90000 --json`을 실행하고, 아무것도 오지 않으면 한 번 더 한다. 보고는 `worker_done`으로 온다. 두 번 다 없으면 `--why slow`이다. 보고가 이미 이 채팅에 왔으면 기다리지 않는다.
