# seogo

[English](README.md) | **한국어**

**seogo는 AI 에이전트 팀이 매 세션을 같은 맥락에서 시작하고 배운 것을 남길 수 있게, 규칙·인물·기억·자료를 평범한 파일로 보관하고 내어 주는 공용 서고다.**

> 상태: 정식 출시 전(0.4 개발 중). 인터페이스가 아직 바뀔 수 있습니다.

Orca를 쓰시나요? [Orca에서 시작하기](#orca에서-시작하기)로 가세요.

## 빠른 시작

**1. 설치** (관리자 권한 불필요, 체크섬 검증)

```sh
# macOS / Linux
curl -fsSL https://github.com/cellaxon/seogo/releases/latest/download/install.sh | sh
```

```powershell
# Windows
irm https://github.com/cellaxon/seogo/releases/latest/download/install.ps1 | iex
```

소스에서 빌드할 수도 있습니다: `cargo install --locked --path .`

macOS용 파일은 릴리스마다 만들지만 **시험하지 않습니다**. 시험은 Windows와 Linux에서만 돌립니다.
Mac에서 안 되는 것이 있으면 이슈로 알려 주세요.

릴리스 파일에는 GitHub 빌드 증명(attestation)이 붙어 있습니다: `gh attestation verify <file> --repo github.com/cellaxon/seogo`.
설치 스크립트는 바이너리를 `SHA256SUMS`와 대조합니다. 설치 스크립트 자체를 먼저
확인하려면, 내려받아 검증한 뒤 실행하세요:

```sh
curl -fsSLO https://github.com/cellaxon/seogo/releases/latest/download/install.sh
gh attestation verify install.sh --repo github.com/cellaxon/seogo && sh install.sh
```

**2. 예제 팀으로 써 보기** (지어낸 인물, 룸 두 개, 기억 몇 개)

```sh
git clone --depth 1 https://github.com/cellaxon/seogo
cp -r seogo/examples/team my-team
cd my-team
seogo check                       # "ok": true, 11 nodes, no warnings
seogo search "event log"          # finds a memory of Ada
seogo bundle session 01           # all a session in room 01 needs: the room, its rules, who is in it
```

마지막에 나온 글이 에이전트가 `context_bundle` 도구를 한 번 불러(`name` = `session`,
`id` = `01`) 받는 내용입니다. `seogo check`가 모르는 설정이 있다고 하면 예제가 설치한
seogo보다 새것입니다. `--branch v<설치한 버전>`을 붙여 clone하세요.

**3. 서버 실행** — 워크스페이스 폴더(`my-team`)에서 하나를 고르세요

* 공유 HTTP 서버 (워크스페이스당 하나, 여러 클라이언트). 터미널 하나를 따로 쓰고, Ctrl+C로 끕니다:

  ```sh
  seogo serve --http              # 127.0.0.1 only
  ```

  다른 터미널에서 `seogo token`을 실행하면 주소 `http://127.0.0.1:47891/mcp/<token>`이
  나옵니다(47891은 예제의 포트이고, `seogo init`은 47821을 권합니다). `seogo service install`은
  로그인할 때 서버를 켜는 명령을 출력합니다.

* stdio (클라이언트가 seogo를 직접 실행): `seogo --workspace <folder> serve`

아래 클라이언트 예시는 `SEOGO_TOKEN`에서 토큰을 읽습니다. 클라이언트를 실행하는
셸에서 설정하세요(`/mcp/` 뒷부분만 넣습니다. 토큰은 비밀이므로 커밋하는 파일과
공유되는 셸 기록에 남기지 마세요):

```sh
export SEOGO_TOKEN="$(seogo token | sed 's#.*/mcp/##')"           # macOS / Linux
```

```powershell
$env:SEOGO_TOKEN = (seogo token) -replace '.*/mcp/', ''          # Windows (this session)
```

**4. 클라이언트 연결** — Claude Code, Codex, Gemini CLI, Antigravity, Cursor,
VS Code, Claude Desktop, Orca: [docs/clients](docs/clients/README.md)와
[adapters/](adapters/)의 템플릿을 보세요. 예를 들어 Claude Code를 HTTP로 연결하려면:

```sh
claude mcp add --scope project --transport http seogo 'http://127.0.0.1:47891/mcp/${SEOGO_TOKEN}'
```

안내 문서와 템플릿에는 포트가 47821로 적혀 있습니다. 이 예제에서는 47891로 바꾸세요.
그런 다음 에이전트에게 `context_bundle`을 name `session`, id `01`로 부르라고 하세요.

어떤 클라이언트든 MCP 없이도 세션 컨텍스트를 얻을 수 있습니다: `seogo bundle`이
(실행 중인 서버에서, 또는 파일에서 바로) 출력해 주므로 세션 시작 훅에 알맞습니다.
프로젝트의 룸과 워크스페이스는
[`.seogo/client.toml`](docs/clients/client-toml.md)에 적습니다.

**5. 내 폴더에 쓰기** (`seogo init`이 몇 가지를 묻고 `seogo.toml`을 씁니다. 기본값은 읽기 전용)

```sh
cd my-notes
seogo init
seogo check                       # loads everything and runs the checks
```

어떤 파일을 읽을지는 설정이 정합니다. `init`은 세 가지 틀 가운데 하나를 씁니다. `notes`는
`notes/**/*.md`를, `personas`는 `people/*` 폴더를(`init`이 첫 인물을 넣으면 `rooms/`와 `rules/`도), `wiki`는 `wiki/**/*.md`를 읽습니다. 파일이 다른
곳에 있으면 `seogo.toml`의 `pattern`(위키는 `pages`)을 고치세요. `seogo check`는 하나도 읽지 못한
종류마다 경고하고 어디를 찾았는지 알려 줍니다. 노트의 id는 파일 이름이라, 여러 폴더에 이름이 같은
파일이 있으면(`docs/a/index.md`, `docs/b/index.md`) 경고 없이 한 노드로 합쳐집니다. `pattern`을
넓힐 때는 같은 소스의 `id`도 `id = { from = "path" }`로 바꾸세요. 첫 인물을 넣으면 `init`이 방 준비에 쓰는
번들도 만듭니다. 넣지 않으면 번들이 없으니
[examples/team](examples/team/seogo.toml)의 `[[bundles]]`를 가져와 시작하세요
([레퍼런스](docs/config.md#bundles)).

**6. 에이전트에게 알리기** — `.seogo/setup.toml`에 `[agents]`를 넣고
`seogo setup --apply`를 실행하면 워크스페이스의 `AGENTS.md`에 모든 에이전트가 따를
seogo 규칙(룸 준비, 도구와 쓰기 권한, 승인, 서버 장애, 기억)이 들어가고, 이후 버전은
아무도 고치지 않은 절만 갱신합니다. `seogo doctor`는 바뀐 도구 이름을 알려 줍니다.
[docs/agents-md.md](docs/agents-md.md)를 보세요.

**7. 에이전트의 도움 받기** (0.4.0부터) — 연결한 에이전트에게 워크스페이스 세팅을 도와 달라고
하세요. `workspace_guide` 도구(또는 `seogo guide`)가 무엇이 빠졌는지, 인물과 방을 함께
어떻게 추가하는지 알려 줍니다. 한 번에 하나씩 묻고, 바꾸기 전에 먼저 확인받습니다.

seogo는 Markdown, JSONL, TOML, YAML 파일이 담긴 폴더를 메모리 안의 그래프로 읽어 들이고,
에이전트가 필요한 컨텍스트를 한 번의 호출로 정확히 가져가게 합니다. 원본은 언제나 파일입니다.

## Orca에서 시작하기

아무것도 없는 상태에서 팀의 인물에게 첫 답을 받기까지입니다. seogo 0.3.1과 지어낸 예제 팀을 씁니다.
[Orca](https://github.com/stablyai/orca)는 봇을 돌리고, seogo는 봇에게 인물과 그 인물이 아는 것을 줍니다.
다른 클라이언트는 [빠른 시작](#빠른-시작)을 보세요.

**1. 봇을 추가합니다.** Orca의 사이드바 **Bots**에서 **+**를 누르고 **새 봇**을 고른 뒤, 빈 봇으로
시작하는 것을 고릅니다. 이름은 `helper`로 하고, 어디에서 도는지 적힌 줄을 확인한 뒤 **생성**을 누릅니다
([Orca의 안내](https://github.com/stablyai/orca/blob/main/docs/site/content/docs/bots/index.mdx), 영어).
팀 폴더를 Orca에 프로젝트로 추가하지 않아도 됩니다. 폴더의 위치는 5번에서 봇에게 알려 줍니다.

아래의 `orca` 명령은 Orca 안의 터미널에서 실행합니다. 다른 터미널에는 이 명령이 없을 수 있고, Linux에서는
이름이 `orca-ide`입니다(`orca`는 화면 낭독기일 수 있습니다). `orca bot list`를 실행하면 봇의 이름이 나옵니다.

**2. seogo를 설치합니다.** Windows(PowerShell):

```powershell
irm https://github.com/cellaxon/seogo/releases/latest/download/install.ps1 | iex
```

macOS / Linux:

```sh
curl -fsSL https://github.com/cellaxon/seogo/releases/latest/download/install.sh | sh
```

macOS와 Linux에서는 설치 프로그램이 `PATH`에 넣으라는 줄을 출력할 수 있습니다. 그 줄을 셸 설정 파일에
넣습니다(macOS의 기본 셸인 zsh는 `~/.zshrc`, bash는 `~/.profile`이나 `~/.bashrc`). macOS용 파일은 시험하지 않았습니다.

그다음 새 터미널을 열어야 명령을 찾습니다. 0.3.1 이상이 나와야 합니다.

```sh
seogo --version
```

**3. 팀을 가져와 서버를 켭니다.** PowerShell과 sh에서 똑같이 됩니다.

```sh
git clone --depth 1 --branch v0.3.1 https://github.com/cellaxon/seogo
cp -r seogo/examples/team my-team
cd my-team
seogo check
seogo serve --http
```

`seogo check`에서 `"ok": true`가 나와야 합니다. 마지막 줄이 서버이므로 이 터미널은 열어 둡니다. 터미널을 하나 더 열어 `my-team`에서 `seogo status`를 실행하면 `"ok":true`가 나옵니다.
나중에 `seogo service install`을 실행하면 로그인할 때마다 서버를 켜는 명령을 출력합니다.

**4. 봇에게 seogo 도구를 줍니다.** Orca 안의 터미널을 열고 `my-team`에서 합니다. 주소에 비밀 토큰이 들어 있는데,
이렇게 하면 직접 복사하지 않아도 됩니다. Windows(PowerShell):

```powershell
orca bot tools add (seogo token) --name seogo --bot helper
```

macOS / Linux:

```sh
orca bot tools add "$(seogo token)" --name seogo --bot helper
```

**5. 봇에게 인물로 답하라고 알려 줍니다.** `~/.orca/bots/helper/SOUL.md`를 편집기로 열어 첫 문단 아래에 이 글을
붙여 넣습니다. `<folder>`는 `my-team`의 전체 경로로 바꿉니다. Windows에서도 `/`로 적습니다. `<id>`는 그대로 둡니다.

```markdown
## 답하기 전에 (seogo)

나는 여기서 일반 비서가 아니다. 언제나 `<folder>` 폴더의 인물 한 명으로 답한다. 인사, 한 줄 질문, 작업 보고도 같다.

1. **준비가 먼저다.** 이 채팅에 방의 자료가 아직 없으면, 맨 처음 할 일은 seogo 도구 `context_bundle`을 name `session`, id `Build`로 부르는 것이다. 채팅 제목이 다른 방의 이름이면 그 이름을 id로 쓴다.
2. **그다음에 말한다.** 주인이 부른 사람이 답하고, 부른 사람이 없으면 팀장이 답한다. 모든 답은 자료에 적힌 그 사람의 이름표로 시작한다. 예: `**🦊 [Build/Lead] Ada Example**:` 그 사람의 말투로, 주인이 쓰는 언어로 답한다.
3. **도구가 없거나 실패하면** 그렇다고 알리고 `seogo --workspace "<folder>" bundle session --room <id> --direct`를 대신 실행한다. `<id>`는 1번에서 정한 id다.
4. **사람이나 방을 바꿀 때는** 그 폴더의 파일을 내 파일 도구로, 이미 있는 것과 같은 모양으로 고친다. 새 방은 `seogo.toml`에도 번호를 더한다. `node_` 도구는 쓰지 않고 토큰을 묻지 않는다. 바뀔 내용을 먼저 보여 주고 좋다는 답을 기다린다. 고친 뒤에는 오류가 없을 때까지 `workspace_check`를 부른다.
```

**6. 인사합니다.** 봇의 **홈 채팅**에서 "안녕! 뭐부터 하면 좋을까?"라고 말합니다. 답이 인물의 이름표로
시작하면 잘 된 것입니다.

> **🦊 [Build/Lead] Ada Example**: 안녕하세요! 먼저 무엇을 만들지 한 줄로 알려 주세요.

| 안 되면 | 볼 것 |
|---|---|
| 봇에게 seogo 도구가 보이지 않음 | `orca bot tools --bot helper`에 `seogo`가 있어야 합니다(토큰이 나올 수 있으니 출력을 남에게 보이지 마세요). 그다음 새 채팅을 엽니다. 열려 있던 채팅에는 없을 수 있습니다. |
| seogo가 실패한다고 답함 | `my-team`에서 `seogo status`를 봅니다. `"running":false`이면 `seogo serve --http`를 다시 실행합니다. |
| 이름표 없이 답함 | 5번의 글이 `SOUL.md`에 있는지, 그 안의 경로가 맞는지 봅니다. 그다음 새 채팅을 엽니다. |

**7. 이제 말로 부탁합니다.** 봇이 바꿀 내용을 보여 주고 좋다는 답을 기다립니다.

- "Build 팀에 디자이너 소라를 추가해 줘. 다정하게 말하고, 한 번에 하나씩 묻는 사람이야."
- "Design 방을 새로 만들고 소라를 그 방 팀장으로 옮겨 줘."

그러면 제목이 `Design`인 채팅은 그 방의 채팅이 됩니다. 더 자세한 것은 [Orca에서 seogo 쓰기](docs/clients/orca.md)(쓰기
권한, 매일 커밋), [모든 설정](docs/config.md), [내 폴더에 쓰기](#빠른-시작)(빠른 시작의 5번)에 있습니다. 문서는 영어입니다.

## 하는 일

- **컨텍스트 번들** — 도구 호출 한 번으로 세션에 필요한 모든 것을 돌려줍니다: 룸의 규칙,
  활동 중인 멤버, 그들의 페르소나 문서와 최근 기억. 지금 파일에 있는
  내용으로 만들고, 서로 맞아야 할 파일이 어긋나면(룸의 멤버 표와 명단) 내주지 않고 거부합니다.
- **멀티 페르소나 관리** — 정체성, 말투, 기억, 그룹, 관계, 자원, 생애 상태(active, dormant,
  left. 떠난 뒤 돌아올 수도 있음)를 갖춘 페르소나. 명단 변경은 추가 전용 이벤트 로그로 남기고, 새 페르소나용
  템플릿과 일괄 조회를 제공합니다.
- **LLM 위키** — 원자료를 넣으면 모델이 `[[links]]`로 서로 연결된 페이지를 쓰고, 색인과
  로그는 위키 도구가 유지합니다. 린트는 깨진 링크, 고아 페이지, 오래된 페이지, 출처 없는 숫자,
  서로 어긋날 수 있는 주장을 찾아 줍니다. 폴더별 구역으로 폴더를 읽기 전용으로 두거나 검사 기준을 따로 줄 수 있고,
  페이지를 고칠 때 내용 해시를 확인해 동시에 고친 내용을 덮어쓰지 않습니다.
- **기억 저장소** — 페르소나가 소유하는 날짜 붙은 한 줄짜리 사실. 에이전트가 도구를 불러
  기록합니다. `seogo memory review`가 새 항목, 기한이 지난 항목, 겹치는 항목을 보여 주며, seogo가
  스스로 합치거나 고쳐 쓰지는 않습니다. 서로 바꿔 쓸 수 있는 두 백엔드: Markdown(git으로 검토 가능) 또는 SQLite(FTS5)이며,
  양방향으로 손실 없이 옮길 수 있습니다. SQLite를 골라도 기억은 git으로 옮겨집니다. `seogo commit`과
  `seogo sync`가 항목별 파일로 내보내 함께 커밋하고, 새로 clone한 폴더는 그 파일로 DB를 다시 만듭니다.
  첫 커밋 때 모든 기억이 git에 들어갑니다. 넣지 않으려면 내보내기 폴더를 `.gitignore`에 적으세요.
- **검색과 관계** — 전문 검색, 별칭, `node_related` 탐색, 구조화된 필터.
- **안전한 쓰기** — 기본값은 읽기 전용. diff를 보여 주는 dry run, 허용 목록, 여러 파일을
  묶는 원자적 트랜잭션, 충돌 감지, 감사 로그, 삭제 대신 보관.
- **코드가 아니라 설정** — 노드 타입, 폴더 구조, 관계, 검사, 번들, 템플릿을 `seogo.toml`에서
  정의합니다.
- **로컬, 비공개** — 워크스페이스당 하나의 공유 서버가 `127.0.0.1`(Streamable HTTP) 또는
  stdio로 동작하며, 서버는 외부로 연결하지 않습니다. 커밋은 `seogo commit`(직접,
  OS 스케줄러에서, 또는 선택적으로 켜는 내장 일일 스케줄에서)만 합니다. `seogo sync`(직접 실행)는
  여기에 더해 fetch와 rebase를 하고, 확인했을 때만 push합니다(태그는 절대 push하지 않음). 알림 훅은 선택 사항이며,
  저장소가 아니라 워크스페이스 밖의 PC별 파일에 적힌 명령만 실행합니다.
- **클라이언트 중립** — 코어는 특정 클라이언트를 모릅니다. 연동은 `adapters/`의 템플릿입니다.

## 명령

```
seogo [--workspace DIR] [--config FILE] <command>
  serve [--http|--stdio] [--port N] [--direct]   status   token [--room NAME]   check
  bundle [name] [target] [--room R] [--format markdown|json] [--direct] [--size]
  get <id>   search <text>   aliases
  import [--dry-run]   export --to <b:path>   migrate --from <b:path> --to <b:path> [--merge|--force] [--dry-run]
  memory add|list|search|review|upgrade   commit [--dry-run]   sync [--dry-run] [--push [--yes | --plan <code>]]
  setup [--apply [--yes | --plan <code>]] [--recheck]   doctor   mirror [--dry-run]   (--plan: from 0.4.0)
  approve <code>   call <tool> --json ARGS [--direct]   init   service install|uninstall
```

설계: [docs/DESIGN.md](docs/DESIGN.md). 설정 레퍼런스: [docs/config.md](docs/config.md).
예시: [examples/](examples/). 호환성(0.x)과 MSRV: [docs/compatibility.md](docs/compatibility.md). 0.1에서 올리기: [docs/upgrade-0.2.md](docs/upgrade-0.2.md). 실행 중인 서버 교체와 되돌리기: [docs/release-checklist.md](docs/release-checklist.md). 예정된 작업: [docs/ROADMAP.md](docs/ROADMAP.md).
변경 내역: [CHANGELOG.md](CHANGELOG.md).

## 라이선스

Copyright (c) 2026 CELLAXON Inc. and seogo contributors.

다음 중 하나로 라이선스됩니다

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

어느 쪽을 택할지는 사용자의 선택입니다.

별도로 명시하지 않는 한, Apache-2.0 라이선스에서 정의하는 바에 따라 여러분이 이 저작물에
포함되도록 의도적으로 제출한 모든 기여는 추가 조건 없이 위와 같이 이중 라이선스됩니다.
