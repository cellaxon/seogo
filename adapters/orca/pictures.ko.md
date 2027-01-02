<!-- find -->
`{command} agent installed --environment local --json`이 이 컴퓨터의 에이전트를 보여 준다. 다음 가운데 거기 있는 첫 번째를 `--agent <id>`로 쓴다: {agents}. 그림을 만들 수 있는지 묻지 않는다. 첫 그림이 오면 안다. 하나도 없으면 다음 항목으로 간다.
<!-- other -->
먼저 다음 가운데 설치된 것이 있는지 본다: {agents} (`{command} agent installed --environment local --json`). 없으면 이것은 빼고, 말하지도 않는다.
<!-- hand-over -->
**맡긴다.** 이 명령은 이 채팅이 시작된 네 폴더에서 실행한다. 그림이 있는 폴더나 사용자의 프로젝트에서는 하지 않는다.

`{command} orchestration worker-start --environment local --agent {agent} --worktree current --task-title "Pictures" --spec-file "{file}"`

그 에이전트가 이 파일을 할 일로 받아 한 번 시작된다. 덧붙이는 말은 없다. 답에 있는 `dispatchId`를 기억해 둔다. 명령이 실패하면(`agent_readiness`: 없거나 로그인하지 않음) 다시 시작하지 않는다. 그때는 `--why unavailable`이다.
<!-- wait -->
**기다린다.** 이번 차례에서 `{command} orchestration check --environment local --wait --types "worker_done,escalation" --timeout-ms 90000 --json`을 실행한다. 이번에 부탁한 것의 `dispatchId`가 적힌 `worker_done`이 그 보고다. 전에 부탁한 것의 보고나 다른 메시지는 답이 아니니 다시 기다린다. 모두 합쳐 3분이 지나도 그 보고가 없으면 `--why slow`이다. 보고가 이미 이 채팅에 왔으면 기다리지 않는다.
<!-- stop -->
**부탁한 에이전트를 이제 아무도 기다리지 않으니 멈춘다.** 시작했고 아직 보고하지 않았을 때만 한다: `{command} orchestration worker-stop --environment local --dispatch <dispatchId>`. (번호를 모르면 `{command} orchestration worker-list --environment local --json`에서 찾는다. 이 그림 때문에 네가 시작했고 아직 `live`인 그 에이전트만이다.) 되지 않으면, 아직 일하고 있을 수 있다고 사용자에게 알린다.
