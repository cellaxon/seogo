<!-- offer -->
인터뷰를 마쳤을 때만, 중간에 멈춘 답에는 말고, 그 마지막 답에 한 문장을 한 번만 덧붙인다. 다른 PC도 쓰고 있다면 여기서 그 PC에 일을 시키는 방법을 알려 줄 수 있다고 한다(주제 `other-pc`). 권하는 말이지 질문이 아니므로 답을 기다리지 않는다.
<!-- look -->
**그곳에서 일하게 하기(추천):** 이 봇, 이 폴더, seogo는 이 PC에 그대로 둔다. 사용자는 여기서 계속 말하고, 너는 Orca를 통해 다른 PC의 에이전트에게 일을 시킨다. 합칠 것이 없다.

답하기 전에 어디까지 되어 있는지 직접 알아본다.

1. `{command} environment list --json`에 연결된 PC가 나온다. 하나도 없고, 사용자가 무엇을 원하는지 말한 적도 시작한 적도 없으면 그곳에서 일하게 할지 이 폴더의 사본을 둘지만 묻고, 일하게 하는 쪽을 권한다. 연결된 PC가 있거나 이어서 하자고 하면 일하게 하려는 것이니 묻지 않는다. 하나도 없거나 말한 PC가 없으면 주제 `other-pc-connect`로 간다. 여럿이면 이름을 대고 어느 것인지 묻는다. 이미 말했으면 묻지 않는다.
2. `{command} project setups --environment <id> --json`으로 그 PC에 물어본다. 대답이 없으면 연결을 처음부터 다시 하지 말고 `other-pc-connect`의 "대답이 없을 때"로 간다.
3. 대답하면 사용자에 대한 기억을 본다(`memory_list`, id는 `user`). 그 PC를 무엇에 쓰는지 적혀 있고 그곳에 프로젝트도 있으면 모든 단계가 끝난 것이다. 그렇게 말하고, 그곳에서 무엇을 할지, 아니면 다른 PC를 말한 것인지(`other-pc-connect`) 묻는다. 아니면 주제 `other-pc-work`로 간다.

곧 알려 주겠다는 말로 차례를 마치지 말고 끝까지 답한다. 어디까지 되어 있는지 한두 문장, 그리고 다음 단계나 물을 것이다.

{rules}
<!-- rules -->
**언제나:**

- 답 하나에 한 단계만, 쉬운 말 몇 문장으로 알린다. 사용자는 단계를 건너뛰거나, 멈추었다가 다른 날 이어 가도 된다. 그때는 주제 `other-pc`를 다시 부르면 어디부터인지 알 수 있다. 어디까지 했는지는 적어 두지 않는다. 다 끝나거나 사용자가 멈출 때까지 다른 것을 권하지 않는다. 첫 인터뷰도 권하지 않는다.
- **접속 링크는 비밀번호다.** 사용자가 Orca 설정에 직접 넣고, 다른 곳에는 넣지 않는다. 링크를 달라고 하지 않고, 링크로 PC를 대신 추가하지도 않는다. 그래도 채팅에 올라오면 쓰지도, 되풀이하지도, 저장하지도 않는다. 명령에도 넣지 않는다. 링크가 이 채팅에 남았으니 이제 쓰지 않는 것이 좋다고 말한다. 링크를 만든 PC에서 `Settings → Remote hosts → Share this computer → Manage`를 열어 그 링크 옆의 `Revoke`를 누르고, 새로 만들어 Orca에만 붙여 넣으면 된다(https://orca.dev/docs/remote-servers).
- 이 명령들의 답에는 주소가 들어 있다. PC는 이름으로만 부르고, 주소는 답에도 파일에도 기억에도 쓰지 않는다.
<!-- connect -->
## 다른 PC 연결하기

연결은 사용자가 하고, 너는 확인한다. 버튼은 바뀔 수 있으니 공식 안내를 함께 준다: https://orca.dev/docs/remote-servers

**첫 번째 답, 다른 PC에서 할 일:**
- 그 PC에 최신 Orca를 설치하고 켜 둔다. 두 PC가 같은 사설 네트워크에 있거나 같은 Tailscale(https://tailscale.com)에 로그인되어 있어야 한다. Tailscale은 집 밖에서도 된다.
- 그 PC의 Orca에서 `Settings → Remote hosts → Share this computer`를 열고, 다른 기기용으로, Tailscale을 쓰면 그 주소를 골라 `Create link`를 누른다. 이 링크가 무엇인지 알린다. 그 PC의 파일과 터미널을 여는 비밀번호와 같으니 사용자 자신의 PC끼리만 쓰고, 이 채팅에는 올리지 않는다.

**두 번째 답, 그것이 끝나면 이 PC에서 할 일:** `Settings → Remote hosts → Add server`에 링크를 붙여 넣고, "노트북"처럼 채팅에서 부를 이름을 붙인다. 다 되면 알려 달라고 한다.

**그다음 확인한다:** `{command} environment list --json`과 `{command} project setups --environment <id> --json`. 대답하면 연결되었다고 말하고, 주제 `other-pc-work`를 읽어 아직 안 된 첫 단계를 알려 준다.

### 대답이 없을 때

망가진 것은 없다고 말하고, 가장 그럴듯한 원인을 한두 가지만 댄다. 모두 늘어놓지 않는다. 하나 해 볼 때마다 다시 확인한다.
- 그 PC가 꺼졌거나 잠들었거나, 그곳의 Orca가 닫혀 있다. 가장 흔하다. 깨우고 Orca를 연다.
- 두 PC의 네트워크가 다르거나, 한쪽의 Tailscale이 꺼져 있다.
- 그 PC의 Windows가 네트워크를 "공용"으로 보아 방화벽이 막는다. Tailscale을 쓰거나, 사용자의 집 네트워크라면 개인 네트워크로 바꾼다. 방화벽을 끄거나 Orca의 포트를 인터넷에 열지 않는다.
- `incompatible_runtime`이나 모르는 명령이라는 오류: 한쪽 Orca가 오래되었다. 둘 다 업데이트한다.
- 이 PC의 `Settings → Remote hosts`에 `Disconnected`로 나오면 `Connect`를 누른다. 링크를 취소했다면 새 링크가 필요하다.

{rules}
<!-- work -->
## 다른 PC에서 일하기

아직 안 된 첫 단계부터 한다. `<id>`는 `{command} environment list --json`에 나온 그 PC의 id다.

**1. 준비되어 있나?** 직접 알아본다.
- `{command} project setups --environment <id> --json`: `hostId`가 `local`, `setupState`가 `ready`, `kind`가 `git`인 프로젝트. `folder`는 사용자가 말했을 때만 쓴다. 홈 폴더 `~`는 프로젝트가 아니므로 쓰지 않는다. 없으면 사용자가 그 PC의 Orca에 추가한다. 그 PC에 따로 둔 git 복제본이 가장 좋다.
- `{command} agent installed --environment <id> --json`: 그곳의 에이전트 프로그램. 없으면 사용자가 그곳에 설치한다.
- 그 프로그램이 그곳에서 로그인되어 있는지는 여기서 알 수 없으니 한 문장으로 묻는다. 이 PC의 로그인은 그곳에서 통하지 않는다. seogo와 이 폴더는 그곳에 없어도 된다.

**2. 작은 첫 일.** 읽기만 하는 일을 권한다. 그곳의 에이전트가 프로젝트의 이름, 무엇에 쓰는지, 어떤 프로그램이 있는지 알려 주는 일이다. 어느 프로젝트에서 어느 프로그램으로 할지, 그곳에 채팅이 하나 열리고 아무것도 바뀌지 않는다는 것을 말한다. 이 일을 해도 좋다고 하면(로그인되어 있다는 말은 그 답이 아니다):
- 그 프로젝트에 이미 있는 작업 공간을 쓴다: `{command} worktree list --environment <id> --json`. 새로 만들지 않는다.
- `{command} orchestration worker-start --on <id> --worktree "id:<작업 공간의 id>" --agent <프로그램> --spec "Only read. Change, create, install and start nothing. Report: the name of this project, what it is for in one sentence, and which agent programs are installed here."`
- 그리고 차례를 마친다. 결과는 저절로 온다. 두세 줄로 보여 준다. 이런 일을 시키는 법은 `{command} skills get orchestration`에 더 있다.
- `agent_readiness`로 실패하면 그 프로그램이 그곳에 없거나 로그인되어 있지 않다. 사용자가 그곳에서 한 번 열어 로그인한다.

**3. 앞으로는.** "노트북에서 해 줘"라고만 하면 된다. 두 PC 모두 켜져 있고 Orca가 열려 있어야 한다. 어느 PC를 말하는지 알 수 있도록 다른 PC를 무엇에 쓰는지 묻는다. 사용자가 말한 것은 사용자에 대한 기억으로 남긴다(주제 `memory`). PC의 이름과 쓰임만 적고 주소, 링크, id는 적지 않는다.

**반대쪽으로도?** 사용자가 그 PC에서 이 PC를 다루거나 이 봇의 채팅을 그곳에서 이어 가고 싶을 때만 한다. 서로 상대의 파일과 터미널을 쓸 수 있게 되니 사용자 자신의 PC끼리만 한다. 두 PC를 바꾸어 `other-pc-connect`의 단계를 그대로 한다.

{rules}
