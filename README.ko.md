# seogo

[English](README.md) | **한국어**

**하나를 물으면, 여러 인물이 저마다의 눈으로 답합니다.**

seogo는 여러 AI 인물에게 의견을 듣는 곳입니다 (MCP 서버). 인물마다 역할과 말투, 기억이 따로 있습니다. 이름을 여럿 부르거나("소라, 벤, 서랑이, 새 가입 화면 어때?") 모두에게 물어보세요("다들 어떻게 생각해?"). 규칙과 기억, 자료를 평범한 파일로 보관하므로 한번 정한 것은 새 대화에서도 이어집니다.

Orca에 맞춰 만들었습니다. MCP를 지원하는 다른 AI 도구에도 연결할 수 있게 했지만 충분히 시험하지 않았고, 일부 기능은 Orca에서만 됩니다. Orca는 CELLAXON의 제품이 아닙니다.

> 상태: 미리 보기(0.x). 인터페이스가 아직 바뀔 수 있습니다.

[Orca에서 시작하기](#orca에서-시작하기)부터 보세요. 다른 도구를 쓴다면 [어디서 무엇이 되는지](#orca와-다른-도구)를 먼저 보고 [빠른 시작](#빠른-시작)으로 가세요.

## Orca에서 시작하기

아무것도 없는 상태에서 첫 대화까지 네 단계이고, 거의 다 채팅으로 합니다. seogo 0.6.1 이상이 필요합니다.
[Orca](https://github.com/stablyai/orca)는 봇을 돌리고, seogo는 봇에게 인물과 방, 그리고 그들이 아는 것을 줍니다.
다른 도구를 쓴다면 아래의 [Orca와 다른 도구](#orca와-다른-도구)를 먼저 보고 [빠른 시작](#빠른-시작)으로 가세요.

**1. 봇을 만듭니다.** Orca의 사이드바 **Bots**에서 **+**를 누르고 **새 봇**을 고른 뒤, 템플릿 없이 처음부터 만드는
것을 고릅니다. 이름은 `helper`로 합니다. 누구이고 무엇을 하는지 적는 칸에 "내 프로젝트를 돕는다."처럼 한 문장을
적습니다. 이 PC에서 도는지 확인하고 **생성**을 누릅니다
([Orca의 안내](https://github.com/stablyai/orca/blob/main/docs/site/content/docs/bots/index.mdx), 영어).

**2. 봇에게 seogo를 준비해 달라고 합니다.** 아래 문장을 그대로 보냅니다.

```text
https://github.com/cellaxon/seogo 를 이 컴퓨터에 설치하고, 내 홈 폴더에 my-team 폴더를 만들어서 너와 연결해 줘. README.ko.md의 "Orca에서 시작하기"를 먼저 읽어. 내가 정할 것은 여기서 하나씩 물어보고, 컴퓨터에 무엇을 하기 전에는 할 일을 쉬운 말로 보여 준 다음 내 대답을 기다려.
```

봇이 묻는 것에 답합니다. 봇은 PC에서 무언가를 바꾸기 전에 무엇을 할지 말하고 좋다는 답을 기다립니다. seogo를 설치하고, 첫 인물들이 있는 폴더를
만듭니다. 폴더를 돌보는 사서 고양이 서랑이, 먼저 해 보는 강아지 보리, 만들기 전에 재 보는 비버 뚝딱입니다.
그리고 자기를 폴더에 연결합니다. 봇은 seogo 도구를 받고, 봇의 지침에는 표시가 붙은 구역 하나가 들어갑니다. seogo 서버도 지금
켜지고, 로그인할 때마다 켜집니다. 봇이 하지 못하면 [터미널](#터미널에서-같은-일-하기)로 합니다.

**3. 새 채팅에서 인사합니다.** 지금 이 채팅에는 새 도구가 없습니다. Orca에는 새 채팅 버튼이 따로 없습니다. 탭이 늘어선 줄에서 **＋**를 누르고
봇의 이름 아래("helper · 사이드 채팅")에 있는 **Claude Code**를 고릅니다. "안녕?"이라고 적습니다. 답이 이름표로 시작하면 잘 된 것입니다.

> **🐱 [사서] 서랑이**: 안녕. 여기를 같이 꾸며 보고 싶은데, 몇 가지만 물어봐도 될까?

좋다고 답합니다. 이곳을 무엇에 쓸지, 인물들이 어떤 세계에 사는지, 나는 누구인지, 또 누가 있으면 좋을지, 이 PC에만
둘 것이 있는지를 한 번에 하나씩, 많아야 일곱 가지 묻습니다. 건너뛰어도 되고 "알아서 해 줘"라고 해도 됩니다. 먼저 요약을 보여 주고, 좋다고 한
뒤에만 적습니다.

**4. 인물들이 보이는 옆 패널을 켭니다.** 이것은 직접 해야 합니다. 왼쪽 사이드바에서 **플러그인** → **설치됨** → 패널에 붙인 이름 → **검토** →
**플러그인 활성화**를 차례로 누릅니다. 그러면 오른쪽에 인물들이 나오고, 누르면 그 인물을 부릅니다. 1.4.246보다 오래된 Orca에는 패널이 없습니다. 나머지는 패널 없이도 됩니다.

**이제 말로 부탁합니다.** 봇이 바꿀 내용을 보여 주고 좋다는 답을 기다립니다.

- "디자이너 소라를 추가해 줘. 다정하게 말하고, 한 번에 하나씩 묻는 인물이야."
- "디자인 방을 새로 만들고 소라가 이끌게 해 줘."

### 준비를 맡은 봇에게

2번의 문장을 받은 봇이 읽는 부분입니다. 사용자의 언어로 말합니다. 아래 번호마다 무엇을 하는지 먼저 쉬운 말로 알리고, 좋다는 답을 기다립니다.
`--yes`는 쓰지 않고, 토큰은 출력하지 않습니다.

1. **설치.** `seogo --version`이 0.6.1 이상이면 건너뜁니다. 더 옛 버전이 있으면 설치 프로그램이 계획부터 보여 주고 어떻게 이어 갈지 알려 줍니다. Windows(PowerShell): `irm https://github.com/cellaxon/seogo/releases/latest/download/install.ps1 | iex`.
   macOS와 Linux: `curl -fsSL https://github.com/cellaxon/seogo/releases/latest/download/install.sh | sh`. 지금 쓰는 셸은 바뀐 `PATH`를 아직 모를 수 있습니다. 그러면
   `seogo` 대신 `& "$env:LOCALAPPDATA\Programs\seogo\bin\seogo.exe"`(PowerShell), `"$LOCALAPPDATA/Programs/seogo/bin/seogo.exe"`(Git Bash), `~/.local/bin/seogo`(macOS, Linux)로 부릅니다.
2. **폴더 만들기.** `seogo init "$HOME/my-team" --preset personas --lang ko --access full`(영어면 `--lang en`). `--access full`의 뜻을 먼저 말합니다. 이 폴더에 연결한
   에이전트가 폴더의 파일을 더하고 고칠 수 있다는 뜻입니다. 원하지 않으면 `--access read-only`로 합니다. 그러면 채팅에서 인물을 더할 수 없습니다. 이 옵션들을 주면
   터미널이 없을 때 아무것도 묻지 않고 보통의 답으로 정합니다. 셸에 터미널이 있으면 빈 입력을 줍니다(`</dev/null`, PowerShell은 `$null | seogo init ...`).
   폴더에 `seogo.toml`이 이미 있으면 이 번호는 건너뜁니다.
3. **연결하면 무엇이 바뀌는지 보여 주기.** 인물들이 나올 패널의 이름을 묻습니다(24자까지, 예: "구성원". `none`이면 만들지 않습니다). 그다음 새 폴더 안에서
   `seogo setup --connect "orca=helper" --lang ko --panel "구성원"`를 실행합니다. `helper` 자리에는 `orca bot list`에 나오는 자기 이름을 씁니다. 이 명령은 아무것도 바꾸지 않습니다.
   `would`라고 표시된 일(말로 나오면 "이 PC에서 할 일" 아래의 것)을 모두 쉬운 말로 알립니다. 지금과 로그인할 때 켜지는 서버, 봇이 받을 도구, 봇의 지침에 들어갈 구역, 패널입니다.
4. **좋다고 하면 실행하기.** 그 답의 `next`에 적힌 명령(`seogo setup --apply ... --plan <코드>`)을 실행합니다. 보여 준 것만 그대로 합니다. 계획이 달라졌다고 하면 새 계획을
   보여 주고 다시 묻습니다. 서버가 답하기 시작했는지는 `seogo status`로 봅니다.
5. **넘겨주기.** 사용자가 하는 3단계와 4단계를 알립니다. **＋**로 새 채팅을 열어 "안녕?"이라고 적는 것과, 패널을 켜는 방법입니다. 이 둘은 봇이 할 수 없고, 이 채팅에는 새 도구가 보이지 않습니다.
   Orca를 다시 켜지 않아도 됩니다. 셸이 `seogo`를 찾지 못할 때 쓸 전체 경로가 봇의 지침에 들어 있습니다.

### 터미널에서 같은 일 하기

2번 대신, Orca 안에서 터미널을 열고 끝까지 그 터미널을 씁니다. Windows(PowerShell):

```powershell
irm https://github.com/cellaxon/seogo/releases/latest/download/install.ps1 | iex
```

macOS / Linux(`PATH`에 넣을 두 줄을 출력할 수 있습니다. 둘 다 붙여 넣습니다. macOS용 파일은 시험하지 않았습니다):

```sh
curl -fsSL https://github.com/cellaxon/seogo/releases/latest/download/install.sh | sh
```

그다음:

```sh
seogo init my-team
```

Enter를 누르면 권하는 답으로 정해집니다. 인물의 언어가 `en`으로 나오면 `ko`를 적습니다. 폴더를 만든 뒤에는 이 폴더의 인물로 답할 봇(`helper`의 번호를 적습니다),
봇에게 줄 안내의 언어(폴더의 언어면 Enter), 매일 할 일, 패널의 이름을 묻습니다. 그다음 이 PC에서 할 일을 모두 보여 줍니다. `y`를 적으면 그대로 합니다. 이어서 3번으로 갑니다.

systemd가 답하지 않는다고 나오면 `my-team`에서 터미널을 하나 더 열어 `seogo serve --http`를 실행하고 그대로 둡니다.
그다음 `my-team`에서 `seogo setup --apply`를 한 번 더 실행합니다. 봇은 서버가 켜져 있을 때만 도구를 받습니다.

이 폴더를 clone한 동료도 같은 명령을 씁니다: `seogo init <폴더>`. 그때는 그 PC에 대한 것만 묻습니다.

### 잘 안 될 때

| 안 되면 | 볼 것 |
|---|---|
| 터미널이 `seogo`를 찾지 못함 | Orca를 껐다가 다시 켜고 새 터미널을 엽니다. 이미 켜져 있던 프로그램은 바뀐 `PATH`를 모를 수 있습니다. 연결된 봇은 지침에 전체 경로가 있어서 다시 켜지 않아도 됩니다. |
| `init`이 중간에 끝남 | `seogo init my-team`을 다시 실행하면 하던 데서 이어집니다. |
| 봇을 묻지 않음 | 같은 터미널에서 `orca bot list`에 `helper`가 나와야 합니다(Linux에서 Orca 밖의 터미널이면 명령이 `orca-ide`입니다). 그다음 `my-team`에서 `seogo setup --apply --connect "orca=helper"`를 실행합니다. |
| 봇에게 seogo 도구가 보이지 않음 | **＋**로 새 채팅을 엽니다. 그래도 없으면 `orca bot tools --bot helper`에 `seogo`가 있는지 봅니다(비밀 토큰이 나올 수 있으니 출력을 남에게 보이지 마세요). |
| seogo가 실패한다고 답함 | `my-team`에서 `seogo status`를 봅니다. `"starting":true`이면 기다립니다. 아니면 `seogo doctor`가 켜지지 않은 까닭을 말합니다. |
| 이름표 없이 답함 | `my-team`에서 `seogo doctor`를 실행하면 봇의 지침에 구역이 있는지 알려 줍니다. 그다음 새 채팅을 엽니다. |
| **설치됨**에 패널이 없음 | `my-team`에서 `seogo setup --apply --panel "구성원"`를 실행하면 만들어집니다. |

**다른 방의 채팅.** 홈 채팅은 첫 방의 채팅입니다. `디자인` 방의 채팅은 **＋**로 새 채팅을 열고 탭의 이름을 방 이름과 똑같이
`디자인`으로 바꾸면 됩니다. 그래도 첫 방의 인물로 답하면 seogo가 채팅을 열게 합니다:
`seogo setup --apply --open-chat "디자인"`. 봇에게 새 방을 만들어 달라고 하면 채팅까지 열어 줄 수 있습니다. 새 PC에서는
`seogo setup --apply --open-chats`가 확인을 받은 뒤 채팅이 없는 방마다 하나씩 엽니다. 그때마다 봇이 한 번 답합니다.

더 자세한 것은 [Orca에서 seogo 쓰기](docs/clients/orca.md)(매일 커밋, 연결 끊기, 손으로 하는 법)와
[모든 설정](docs/config.md)에 있습니다. 문서는 영어입니다.

## Orca와 다른 도구

seogo는 Orca에서 매일 쓰고 있습니다. 다른 도구 가운데 써 본 것은 둘뿐이고, 그것도 일부입니다. Claude Code는 명령줄의 자동 실행(`claude -p`)으로만,
Codex는 연결만 시험했습니다. Gemini CLI, Antigravity, Cursor, VS Code, Claude Desktop은 안내 글과 설정 본보기만 있고 시험하지
않았습니다.

| | 무엇 |
|---|---|
| Orca에서만 | 명령 하나로 연결, 채팅 제목으로 방 알아보기, 방의 채팅 열기, 인물 옆 패널, 옵션 하나로 매일 커밋 |
| 다른 곳에서는 손이 더 감 | 연결, 방, 방 토큰, 매일 커밋 |
| 서버와 폴더의 기능이라 같음 | 인물, 방, 규칙, 기억, 위키, 검색, 되돌리기, 사진, 이름 바꾸기, 검사, 업데이트 |

전체 목록과 언제 무엇을 시험했는지는 [docs/clients](docs/clients/README.md)에 있습니다(영어).

## 빠른 시작

다른 도구를 쓰거나, 업그레이드하거나, 예제 팀을 먼저 써 볼 때 보세요. Orca에서 시작할 때는 [Orca에서 시작하기](#orca에서-시작하기)만 보면 됩니다.

**1. 설치** (관리자 권한 불필요, 체크섬 검증)

```sh
# macOS / Linux
curl -fsSL https://github.com/cellaxon/seogo/releases/latest/download/install.sh | sh
```

```powershell
# Windows
irm https://github.com/cellaxon/seogo/releases/latest/download/install.ps1 | iex
```

저장소를 clone한 폴더에서 소스로 빌드할 수도 있습니다: `cargo install --locked --path .`

macOS용 파일은 릴리스마다 만들지만 **시험하지 않습니다**. 시험은 Windows와 Linux에서만 합니다.
Mac에서 안 되는 것이 있으면 이슈로 알려 주세요.

릴리스 파일에는 GitHub 빌드 증명(attestation)이 붙어 있습니다: `gh attestation verify <file> --repo cellaxon/seogo`.
설치 스크립트는 바이너리를 `SHA256SUMS`와 대조하고, `gh`가 깔려 있고 로그인되어 있으면 빌드 증명도 확인합니다. 설치 스크립트 자체를 먼저
확인하려면, 내려받아 검증한 뒤 실행하세요:

```sh
curl -fsSLO https://github.com/cellaxon/seogo/releases/latest/download/install.sh
gh attestation verify install.sh --repo cellaxon/seogo && sh install.sh
```

**이미 쓰고 있다면:** `seogo update`를 실행하세요. 새 버전을 내려받아 실행 중인 서버마다 그 작업 영역을 먼저 검사하고, 할 일을 보여 준 뒤 묻습니다.
그다음 프로그램을 바꾸고 서버를 하나씩 다시 켭니다. 켜지지 않는 서버가 있으면 모두 이전 버전으로 되돌립니다. 나중에 되돌리려면
`seogo update --back`을 쓰고, 중간에 끊긴 업데이트는 `seogo update`를 다시 실행하면 이어집니다. 끝나면 에이전트 프로그램에서 새 채팅을
여세요. macOS에서는 프로그램만 바꾸고 서버를 다시 켜는 명령을 알려 줍니다. 0.3.x와 0.4.0에는 이 명령이 없으니 위의 설치 명령을 한 번 더
실행하세요. 같은 일을 합니다. 그보다 아래 버전은
[Replace the version on a computer](docs/release-checklist.md#2-replace-the-version-on-a-pc)를 손으로 따라 하세요. 자세한 설명도 여기에 있습니다.

**2. 예제 팀으로 써 보기** (지어낸 인물, 방 두 개, 기억 몇 개)

```sh
git clone --depth 1 https://github.com/cellaxon/seogo
cp -r seogo/examples/team my-team
cd my-team
seogo check                       # "ok": true, 노드 15개, 경고 없음
seogo search "event log"          # Ada의 기억을 찾음
seogo bundle session 01           # 01번 방의 세션에 필요한 모든 것: 방, 규칙, 그 방의 인물
```

마지막 명령의 출력이 에이전트가 `context_bundle` 도구를 한 번 호출해(`name` = `session`,
`id` = `01`) 받는 내용입니다. `seogo check`가 모르는 설정이 있다고 하면 예제가 설치된
seogo보다 새 버전입니다. `--branch v<설치한 버전>`을 붙여 clone하세요.

**3. 서버 실행**: 작업 영역 폴더(`my-team`)에서 하나를 고르세요

* 공유 HTTP 서버 (작업 영역마다 하나, 모든 클라이언트가 함께 씀). 터미널 하나를 따로 쓰고, Ctrl+C로 끕니다:

  ```sh
  seogo serve --http              # 127.0.0.1 전용
  ```

  다른 터미널을 열어 `my-team` 폴더에서 `seogo token`을 실행하면 주소 `http://127.0.0.1:47891/mcp/<token>`이
  나옵니다(47891은 예제의 포트이고, `seogo init`은 47821이나 그다음 빈 포트를 권합니다).
  `seogo init`이 만든 폴더에서는 `seogo setup --apply`가 서버를 지금 켜고, 로그인할 때마다 켜지게 합니다.

* stdio (클라이언트가 seogo를 직접 실행): `seogo --workspace <folder> serve`

아래 클라이언트 예시는 `SEOGO_TOKEN`에서 토큰을 읽습니다. 클라이언트를 실행하는
셸에서 설정하세요(`/mcp/` 뒷부분만 넣습니다. 토큰은 비밀이므로 커밋하는 파일과
공유되는 셸 기록에 남기지 마세요):

```sh
export SEOGO_TOKEN="$(seogo token | sed 's#.*/mcp/##')"           # macOS / Linux
```

```powershell
$env:SEOGO_TOKEN = (seogo token) -replace '.*/mcp/', ''          # Windows (현재 세션)
```

**4. 클라이언트 연결**: 도구마다 [docs/clients](docs/clients/README.md)에 안내가 있고, 어디까지 시험했는지도 적혀 있습니다.
템플릿은 [adapters/](adapters/)에 있습니다. 예를 들어 Claude Code를 HTTP로 연결하려면:

```sh
claude mcp add --scope project --transport http seogo 'http://127.0.0.1:47891/mcp/${SEOGO_TOKEN}'
```

안내 문서와 템플릿에는 포트가 47821로 적혀 있습니다. 이 예제에서는 47891로 바꾸세요.
그런 다음 에이전트에게 `context_bundle`을 name `session`, id `01`로 호출하라고 하세요.

세션 컨텍스트는 MCP 없이도 얻을 수 있습니다. `seogo bundle`이 실행 중인 서버나 파일에서
컨텍스트를 바로 출력하므로, 명령을 실행할 수 있는 도구라면 세션 시작 훅 같은 곳에서 쓸 수 있습니다.
프로젝트의 방과 작업 영역은
[`.seogo/client.toml`](docs/clients/client-toml.md)에 적습니다.

**5. 내 폴더에서 시작하기**: `seogo init`이 몇 가지를 묻고 `seogo.toml`을 만듭니다. 쓰기 권한도
묻습니다. 첫 인물을 넣으면 모든 방에 쓰기 권한을 주는 것을, 넣지 않으면 읽기 전용을 권합니다.

```sh
seogo init my-notes               # 새 폴더나 이미 있는 폴더(동료의 저장소를 clone한 폴더도 됨)
cd my-notes
```

터미널에서는 이어서 이 PC를 설정합니다. 할 일을 먼저 보여 주고 묻습니다. 좋다고 하면 토큰을 만들고,
에이전트가 따를 규칙을 `AGENTS.md`에 쓰고, 서버를 지금 켜고 로그인할 때마다 켜지게 합니다(Windows와 Linux.
macOS도 하지만 시험하지 않았습니다). `seogo setup`은 나중에도 같은 계획을 보여 주고, `--apply`를 붙이면 그대로 실행합니다.
`seogo check`는 전부 읽어 보고 검사합니다.

어떤 파일을 읽을지는 설정이 정합니다. `init`은 세 가지 틀 가운데 하나를 씁니다. `notes`는
`notes/**/*.md`를, `wiki`는 `wiki/**/*.md`를 읽습니다. `personas`는 `init`이 첫 인물을 넣으면 목록 `people.jsonl`과 `rooms.jsonl`,
폴더 `people/`, `rooms/`, `rules/`, `memories/`를 읽고, 넣지 않으면 `people/*`만 읽습니다. 파일이 다른
곳에 있으면 `seogo.toml`의 `pattern`(위키는 `pages`)을 고치세요. `seogo check`는 하나도 읽지 못한
종류마다 경고하고 어디를 찾았는지 알려 줍니다. 노트의 id는 파일 이름이라, 여러 폴더에 이름이 같은
파일이 있으면(`docs/a/index.md`, `docs/b/index.md`) 한 노드로 합쳐지고 `seogo check`가 알려 줍니다. `pattern`을
넓힐 때는 같은 소스의 `id`도 `id = { from = "path" }`로 바꾸세요. 첫 인물을 넣으면 `init`이 방 준비에 쓰는
번들도 만듭니다. 넣지 않으면 번들이 없으니
[examples/team](examples/team/seogo.toml)의 `[[bundles]]`를 가져와 시작하세요
([레퍼런스](docs/config.md#bundles)).

**6. 에이전트에게 알리기**: `seogo init`을 썼다면 이미 되어 있습니다. `.seogo/setup.toml`에 `[agents]`가 없는
작업 영역이라면 넣고 `seogo setup --apply`를 실행하세요. 작업 영역의 `AGENTS.md`에 모든 에이전트가 따를
seogo 규칙(방 준비, 도구와 쓰기 권한, 승인, 서버 장애, 기억)이 들어가고, 이후 버전은
아무도 고치지 않은 구역만 갱신합니다. `seogo doctor`는 바뀐 도구 이름을 알려 줍니다.
[docs/agents-md.md](docs/agents-md.md)를 보세요.

**7. 에이전트의 도움 받기**: 연결한 에이전트에게 작업 영역 설정을 도와 달라고
하세요. `workspace_guide` 도구(또는 `seogo guide`)가 무엇이 빠졌는지, 인물과 방을 함께
어떻게 추가하는지 알려 줍니다. 한 번에 하나씩 묻고, 바꾸기 전에 먼저 확인받습니다.

**다 괜찮은지 보기**: `seogo doctor --format text`가 쉬운 말로 알려 줍니다. `seogo doctor --fix`는
seogo가 고칠 수 있는 것을 보여 주고, 물어본 뒤 고칩니다([자세히](docs/config.md#seogo-doctor-in-plain-words-and-what-it-can-fix)).

seogo는 Markdown, JSONL, TOML, YAML 파일이 담긴 폴더를 메모리 안의 그래프로 읽어 들이고,
에이전트가 필요한 컨텍스트를 한 번의 호출로 정확히 가져가게 합니다. 원본은 언제나 파일입니다.

## 하는 일

- **컨텍스트 번들**: 도구 호출 한 번으로 세션에 필요한 모든 것을 돌려줍니다: 방의 규칙,
  활동 중인 멤버 목록, 그리고 말하는 인물들의 문서와 최근 기억. 지금 파일에 있는
  내용으로 만들고, 서로 맞아야 할 파일이 어긋나면(방의 멤버 표와 명단) 내주지 않고 거부합니다.
- **여러 인물 관리**: 정체성, 말투, 기억, 그룹, 관계, 자원, 생애 상태(active, dormant,
  left. 떠난 뒤 돌아올 수도 있음)를 갖춘 인물. 명단 변경은 추가 전용 이벤트 로그로 남기고, 새 인물용
  템플릿과 일괄 조회를 제공합니다.
- **LLM 위키**: 원자료를 넣으면 모델이 `[[links]]`로 서로 연결된 페이지를 쓰고, 색인과
  로그는 위키 도구가 유지합니다. 린트는 깨진 링크, 고아 페이지, 오래된 페이지, 출처 없는 숫자,
  서로 어긋날 수 있는 주장을 찾아 줍니다. 폴더별 구역으로 폴더를 읽기 전용으로 두거나 검사 기준을 따로 줄 수 있고,
  페이지를 고칠 때 내용 해시를 확인해 동시에 고친 내용을 덮어쓰지 않습니다.
- **기억 저장소**: 인물마다 갖는 날짜 붙은 한 줄짜리 사실. 에이전트가 도구를 호출해
  기록합니다. `seogo memory review`가 새 항목, 기한이 지난 항목, 겹치는 항목을 보여 주며, seogo가
  스스로 합치거나 고쳐 쓰지는 않습니다. Markdown(git으로 검토 가능)과 SQLite(FTS5) 두 백엔드를 바꿔 쓸 수 있으며,
  양방향으로 손실 없이 옮길 수 있습니다. SQLite를 골라도 기억은 git으로 옮겨집니다. `seogo commit`과
  `seogo sync`가 항목별 파일로 내보내 함께 커밋하고, 새로 clone한 폴더는 그 파일로 DB를 다시 만듭니다.
  첫 커밋 때 모든 기억이 git에 들어갑니다. 넣지 않으려면 내보내기 폴더를 `.gitignore`에 적으세요.
- **이 PC에만 두는 기억**: 건강, 돈, 가족 이야기는 이 PC에만 둘 수 있습니다. 커밋, 푸시, 검색, 내보내기에 들어가지
  않고, 원하면 아주 지웁니다. 암호화하지는 않습니다. [방법](docs/config.md#private-memory).
- **인물 사진**: 인물마다 대표 사진 하나, 답에 쓰는 웃음 같은 [표정](docs/config.md#expressions), 새 그림을 만들 때 보는 레퍼런스, 장면과 설명을 적은
  추가 사진. 에이전트에게 사진을 정리해 달라고 하면 한 번에 하나씩 묻고, 멈춘 곳부터 이어 갑니다. 목록은 seogo가
  관리하고, 인물이나 장면으로 찾거나 무작위로 한 장을 고릅니다. 원래 파일은 옮기거나 지우지 않습니다.
- **그림까지 갖춘 새 인물**: "새 인물 만들어 줘"라고 하세요. 에이전트가 후보 셋을 그려 주면 하나를 고르고 이름을 함께 정합니다. 전신과 표정 몇 가지, 장면도 그려 주고, 가진 그림을 써도 됩니다. 다섯 번쯤 묻고,
  언제든 멈췄다가 이어서 할 수 있습니다. "벤의 그림을 만들어 줘"처럼 이미 있는 인물도 됩니다. 빠진 그림만 채우거나 한 벌을 새로 만듭니다. 명령을 실행할 수 있는 에이전트가 필요합니다. [방법](docs/config.md#somebody-new).
- **사진과 영상 보관**: 채팅에서 "이 사진 보관해 줘"라고 하세요. 사진은 찍은 장소를 뺀 작은 사본으로, 영상은 그대로 복사해
  설명과 함께 보관합니다. 원본은 제자리에 있습니다. `seogo.toml`에 새 파일을 둘 자리를 정해 두어야 합니다. [방법](docs/config.md#keeping-a-photo).
- **이름 바꾸기**: 인물이나 방의 이름을 바꾸면 글, 폴더, 사진, 기억에 적힌 이름이 한 번에 바뀝니다. 바뀔 곳을 먼저
  보여 주고, 되돌릴 수도 있습니다. [방법](docs/config.md#changing-a-name).
- **꾸러미와 백업**: 인물과 세계를 파일 하나로 남에게 주거나(기억은 들어가지 않습니다) 남이 만든 꾸러미를 넣을 수 있습니다. 기억까지 든 폴더 전체의
  백업은 나만 보관합니다. [꾸러미](docs/config.md#a-pack-of-somebody-else), [백업](docs/config.md#backups).
- **얼굴을 눌러 부르기**: Orca에서는 폴더의 인물들을 오른쪽 옆 패널에 둘 수 있습니다. 얼굴을 누르면 고른 방의 채팅에서
  그 인물을 부릅니다. [방법](docs/clients/orca.md#the-people-beside-the-chats).
- **여러 PC에서 쓰기**: 봇은 폴더, seogo와 함께 PC 한 대에만 두고, 다른 PC는 Orca의 원격 연결로 이어 봇이 그곳에 일을 시키게 하세요.
  봇과의 채팅도 그곳에서 이어 갈 수 있고, 합칠 것이 없습니다. "다른 PC도 쓰고 싶어"라고 말하거나 [방법](docs/clients/orca.md#several-computers)을 보세요. 늘 켜 둘 PC가 없거나
  오프라인에서 일해야 하면 PC마다 저장소 사본을 둘 수 있습니다. `seogo sync`로 합치거나, [직접 켜 두면](docs/config.md#receiving-from-other-pcs) 다른 PC가 올린 것을 서버가 받아 옵니다.
- **검색과 관계**: 전문 검색, 별칭, `node_related` 탐색, 구조화된 필터.
- **안전한 쓰기**: 설정에서 허락하지 않으면 읽기 전용. diff를 보여 주는 dry run, 허용 목록, 여러 파일을
  묶는 원자적 트랜잭션, 충돌 감지, 감사 로그, 삭제 대신 보관.
- **코드가 아니라 설정**: 노드 타입, 폴더 구조, 관계, 검사, 번들, 템플릿을 `seogo.toml`에서
  정의합니다.
- **로컬, 비공개**: 작업 영역마다 하나의 공유 서버가 `127.0.0.1`(Streamable HTTP) 또는
  stdio로 동작하며, 서버는 외부로 연결하지 않습니다. 다른 PC가 올린 것을 받도록 켰을 때(`seogo setup --apply --receive 30`)만 원격 저장소에서 가져옵니다. 커밋은 `seogo commit`(직접,
  OS 스케줄러에서, 또는 선택적으로 켜는 내장 일일 스케줄에서), `seogo sync`(직접, 또는 선택적으로 켜는 매일 밤 작업에서), 확인한 뒤의
  `seogo doctor --fix`만 합니다. `seogo sync`는 fetch도 하고, 다른 PC의 커밋 위에 이 PC의 커밋을 다시 얹으며, 확인했을 때만
  push합니다. 매일 밤 작업은 `--nightly push`로 켰을 때만 push합니다. 태그는 절대 push하지 않습니다. 알림 훅은 선택 사항이며,
  저장소가 아니라 작업 영역 밖의 PC별 파일에 적힌 명령만 실행합니다.
- **Orca에 맞춤**: 일부 기능은 [Orca에서만](#orca와-다른-도구) 됩니다. 도구마다 다른 부분은 코어와 나누어 `adapters/`에 둡니다.

## 명령

```
seogo [--workspace DIR] [--config FILE] <command>
  serve [--http|--stdio] [--port N] [--direct]   status   token [--room NAME]   check
  bundle [name] [target] [--room R] [--format markdown|json] [--direct] [--size]
  get <id>   search <text>   aliases
  import [--dry-run]   export --to <b:path> [--private-only]   migrate --from <b:path> --to <b:path> [--merge|--force] [--dry-run]
  memory add|list|search|review|upgrade|pending   commit [--dry-run]   sync [--dry-run] [--push [--yes | --plan <code>]] [--receive]
  setup [--apply [--yes | --plan <code>]] [--recheck] [--receive <minutes>|off]   doctor [--format text] [--fix]   mirror [--dry-run] [--private yes|no]
  update [--to VERSION | --from DIR | --back] [--plan <code>]   rename <id>   summary   guide [topic]   flush
  pack check|import|export   backup [--people WHO] [--private]   restore <backup> --into DIR | --people WHO
  approve [<code>]   call <tool> --json ARGS [--direct]   init [DIR]   service install|uninstall
```

설계: [docs/DESIGN.md](docs/DESIGN.md). 설정 레퍼런스: [docs/config.md](docs/config.md).
예시: [examples/](examples/). 호환성(0.x)과 MSRV: [docs/compatibility.md](docs/compatibility.md). 0.1에서 올리기: [docs/upgrade-0.2.md](docs/upgrade-0.2.md). 실행 중인 서버 교체와 되돌리기: [docs/release-checklist.md](docs/release-checklist.md). 예정된 작업: [docs/ROADMAP.md](docs/ROADMAP.md).
변경 내역: [CHANGELOG.md](CHANGELOG.md).

## 라이선스

Copyright (c) 2026 CELLAXON Inc. and seogo contributors.

다음 중 하나로 라이선스됩니다

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

어느 쪽을 택할지는 사용자의 선택입니다. 프로그램에 든 라이브러리는 저마다 라이선스가 있습니다: [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt). 내려받는 묶음에도 들어 있습니다.

별도로 명시하지 않는 한, Apache-2.0 라이선스에서 정의하는 바에 따라 여러분이 이 저작물에
포함되도록 의도적으로 제출한 모든 기여는 추가 조건 없이 위와 같이 이중 라이선스됩니다.
