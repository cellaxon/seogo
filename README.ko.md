# seogo

[English](README.md) | **한국어**

**seogo는 AI 에이전트 팀이 매 세션을 같은 맥락에서 시작하고 배운 것을 남길 수 있게, 규칙·인물·기억·자료를 평범한 파일로 보관하고 내어 주는 공용 서고다.**

> 상태: 정식 출시 전(0.2). 인터페이스가 아직 바뀔 수 있습니다.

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

릴리스 파일에는 GitHub 빌드 증명(attestation)이 붙어 있습니다: `gh attestation verify <file> --repo github.com/cellaxon/seogo`.
설치 스크립트는 바이너리를 `SHA256SUMS`와 대조합니다. 설치 스크립트 자체를 먼저
확인하려면, 내려받아 검증한 뒤 실행하세요:

```sh
curl -fsSLO https://github.com/cellaxon/seogo/releases/latest/download/install.sh
gh attestation verify install.sh --repo github.com/cellaxon/seogo && sh install.sh
```

**2. 폴더 설명하기** (몇 가지를 묻고 `seogo.toml`을 씁니다. 기본값은 읽기 전용)

```sh
cd my-notes
seogo init
seogo check                       # loads everything and runs the checks
```

**3. 서버 실행** — 하나를 고르세요

* 공유 HTTP 서버 (워크스페이스당 하나, 여러 클라이언트):

  ```sh
  seogo serve --http              # 127.0.0.1 only
  seogo token                     # prints http://127.0.0.1:47821/mcp/<token>
  seogo service install           # prints the command that starts it at login
  ```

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
claude mcp add --scope project --transport http seogo "http://127.0.0.1:47821/mcp/\${SEOGO_TOKEN}"
```

어떤 클라이언트든 MCP 없이도 세션 컨텍스트를 얻을 수 있습니다: `seogo bundle`이
(실행 중인 서버에서, 또는 파일에서 바로) 출력해 주므로 세션 시작 훅에 알맞습니다.
프로젝트의 룸과 워크스페이스는
[`.seogo/client.toml`](docs/clients/client-toml.md)에 적습니다.

**5. 에이전트에게 알리기** — `.seogo/setup.toml`에 `[agents]`를 넣고
`seogo setup --apply`를 실행하면 워크스페이스의 `AGENTS.md`에 모든 에이전트가 따를
seogo 규칙(룸 준비, 도구와 쓰기 권한, 승인, 서버 장애, 기억)이 들어가고, 이후 버전은
아무도 고치지 않은 절만 갱신합니다. `seogo doctor`는 바뀐 도구 이름을 알려 줍니다.
[docs/agents-md.md](docs/agents-md.md)를 보세요.

seogo는 Markdown, JSONL, TOML, YAML 파일이 담긴 폴더를 메모리 안의 그래프로 읽어 들이고,
에이전트가 필요한 컨텍스트를 한 번의 호출로 정확히 가져가게 합니다. 원본은 언제나 파일입니다.

## 하는 일

- **컨텍스트 번들** — 도구 호출 한 번으로 세션에 필요한 모든 것을 돌려줍니다: 룸의 규칙,
  활동 중인 멤버, 그들의 페르소나 문서와 최근 기억. 원본과 대조해 검증하므로 낡은
  컨텍스트는 제공하지 않고 거부합니다.
- **멀티 페르소나 관리** — 정체성, 말투, 기억, 그룹, 관계, 자원, 생애 상태(active, dormant,
  left, returned)를 갖춘 페르소나. 명단 변경은 추가 전용 이벤트 로그로 남기고, 새 페르소나용
  템플릿과 일괄 조회를 제공합니다.
- **LLM 위키** — 원자료를 넣으면 모델이 `[[links]]`로 서로 연결된 페이지를 쓰고, 색인과
  로그는 자동으로 유지되며, 깨진 링크, 고아 페이지, 오래된 페이지, 출처 없는 주장, 모순을
  린트로 잡아냅니다. 폴더별 구역으로 폴더를 읽기 전용으로 두거나 검사 기준을 따로 줄 수 있고,
  페이지를 고칠 때 내용 해시를 확인해 동시에 고친 내용을 덮어쓰지 않습니다.
- **기억 저장소** — 페르소나가 소유하는 날짜 붙은 한 줄짜리 사실. 자동으로 기록하고 주기적으로
  정리합니다. 서로 바꿔 쓸 수 있는 두 백엔드: Markdown(git으로 검토 가능) 또는 SQLite(FTS5)이며,
  양방향으로 손실 없이 옮길 수 있습니다. SQLite를 골라도 기억은 git으로 옮겨집니다. `seogo commit`과
  `seogo sync`가 항목별 파일로 내보내 함께 커밋하고, 새로 clone한 폴더는 그 파일로 DB를 다시 만듭니다.
  첫 커밋 때 모든 기억이 git에 들어갑니다. 넣지 않으려면 내보내기 폴더를 `.gitignore`에 적으세요.
- **검색과 관계** — 전문 검색, 별칭, `node_related` 탐색, 구조화된 필터.
- **안전한 쓰기** — 기본값은 읽기 전용. diff를 보여 주는 dry run, 허용 목록, 여러 파일을
  묶는 원자적 트랜잭션, 충돌 감지, 감사 로그, 삭제 대신 보관.
- **코드가 아니라 설정** — 노드 타입, 폴더 구조, 관계, 검사, 번들, 템플릿을 `seogo.toml`에서
  정의합니다.
- **로컬, 비공개** — 워크스페이스당 하나의 공유 서버가 `127.0.0.1`(Streamable HTTP) 또는
  stdio로 동작하며, 외부로 나가는 네트워크 연결이 없습니다. Git은 `seogo commit`(직접,
  OS 스케줄러에서, 또는 선택적으로 켜는 내장 일일 스케줄에서)과 `seogo sync`(직접 실행.
  확인했을 때만 push하며 태그는 절대 push하지 않음)에서만 실행됩니다. 알림 훅은 선택 사항이며,
  저장소가 아니라 워크스페이스 밖의 PC별 파일에 적힌 명령만 실행합니다.
- **클라이언트 중립** — 코어는 특정 클라이언트를 모릅니다. 연동은 `adapters/`의 템플릿입니다.

## 명령

```
seogo [--workspace DIR] [--config FILE] <command>
  serve [--http|--stdio] [--port N] [--direct]   status   token [--room NAME]   check
  bundle [name] [target] [--room R] [--format markdown|json] [--direct] [--size]
  get <id>   search <text>   aliases
  import [--dry-run]   export --to <b:path>   migrate --from <b:path> --to <b:path> [--merge|--force] [--dry-run]
  memory add|list|search|review|upgrade   commit [--dry-run]   sync [--dry-run] [--push [--yes]]
  setup [--apply [--yes]] [--recheck]   doctor   mirror [--dry-run]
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
