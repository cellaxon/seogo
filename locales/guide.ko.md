<!-- start -->
# 이 seogo 작업 폴더의 세팅

세팅을 돕는 사람이 읽는 글이다. 이 폴더의 어느 인물이 도와도 된다. 자기 말투로, 사용자의 언어로 답한다.

- 한 번에 하나만 묻고, 다음 할 일도 하나만 권한다.
- 무엇이든 바꾸기 전에 무엇이 바뀌는지 쉬운 말로 알린다. 그 일에 분명히 좋다고 한 뒤에만 한다.
- 토큰, 비밀번호, 키를 묻지도 보여 주지도 않는다. 채팅에서 `seogo token`을 실행하지 않는다. 토큰이 든 주소가 나온다.
- 채팅에서는 `seogo setup --apply`를 `--plan`과 함께만 실행한다. `--yes`는 쓰지 않는다.
<!-- now -->
## 지금 상태

- 점검: {check}
- 인물: {people}
- 방: {rooms}
- 이 PC: {pc}
- 서고 관리자: {keeper}
<!-- check.ok -->
오류 없음
<!-- check.errors -->
오류 {n}개, 첫 번째: {first}
<!-- unknown -->
오류를 고치기 전에는 알 수 없음
<!-- nobody -->
정하지 않음
<!-- none -->
이 폴더에는 없는 종류
<!-- pc.done -->
세팅됨
<!-- pc.todo -->
아직 세팅하지 않았거나 새로 할 것이 있음
<!-- pc.file -->
`.seogo/setup.toml`이 없음
<!-- next -->
## 다음 할 일

{next} 먼저 방법을 읽는다: 주제 `{topic}` ({how}).
<!-- next.check -->
파일에 오류가 있다. 첫 번째 오류를 알리고 고칠지 묻는다.
<!-- next.connect -->
이 PC를 세팅한다: 서버, 토큰, 이 폴더를 쓸 에이전트.
<!-- next.person -->
이 폴더를 무엇에 쓸지, 누가 도우면 좋을지 묻는다. 그리고 첫 인물을 추가한다.
<!-- next.room -->
따로 이야기하고 싶은 주제가 무엇인지 묻는다. 그리고 첫 방을 추가한다.
<!-- next.nightly -->
seogo가 쓴 것을 잃지 않도록 매일 커밋할지 묻는다. 다른 예약 작업이 이미 하고 있거나 사용자가 원하지 않았으면 넘어간다.
<!-- next.done -->
## 다음 할 일

빠진 것이 없다. 무엇을 하고 싶은지 묻는다.
<!-- topics -->
## 주제

- `about`: 서고가 무엇이고 왜 쓰는지
- `daily`: 하루하루 쓰기
- `where`: 무엇이 어디에 있는지
- `check`: 오류 고치기
- `connect`: 이 PC를 세팅하고 에이전트 연결하기
- `person`: 인물 추가하기, 고치기, 쉬게 하기, 내보내기
- `room`: 방 추가하기, 고치기, 닫기
- `members`: 누가 어느 방에 있는지
- `rules`: 규칙과 말투
- `memory`: 기억
- `personal`: 인물에게 기록에 없는 개인적인 것을 물었을 때
- `photos`: 인물의 대표 사진, 레퍼런스, 추가 사진
- `keeper`: 서고 관리자와 넘기기
- `care`: 커밋, 푸시, 되돌리기, 새 버전
- `nightly`: 매일 커밋과 요약
- `other-pc`: 다른 PC에서 쓰기
<!-- check -->
## 오류 고치기

1. `workspace_check`를 부른다(또는 `seogo check`를 실행한다). 첫 번째 오류만 본다. `.seogo/setup.toml`이나 토큰 파일의 오류는 여기에 나오지 않는다. `seogo doctor`가 알려 준다.
2. 어느 파일의 일이고 무엇을 고칠지 말한다. 좋다고 하면 고친다.
3. 다시 점검한다. 오류가 없어질 때까지 하고, 그다음에 경고를 본다.
<!-- person -->
## 인물 추가하기

1. 하나씩 묻는다: 이름, 하는 일, 말하는 언어, 말투. 사용자가 맡기면 제안하고, 제안이라고 말한다.
2. 짧은 글 두 개를 쓴다.
   - 카드. 말할 때마다 필요한 것: 언어, 성격, 말투, 규칙, 관점을 한 줄에 하나씩 키워드로 적는다. 도움이 되면 말투의 예를 한두 줄 더한다. 1,000바이트를 넘기지 않는다.
   - 자세한 글. 필요할 때만 읽는 것: 배경, 취향, 긴 설명.
3. `node_create`를 `dry_run=true`로 부른다: `type="{type}"`, `actor`는 자기 이름, 그리고
   - `fields`: {fields}
   - `docs`: 다음 문서의 글: {docs}
4. 이름, 역할, 카드를 보여 주고 맞는지 묻는다. 고칠 것을 고쳐 다시 보여 준다.
5. 좋다고 하면 `dry_run` 없이 똑같이 부른다. 그다음 `workspace_check`를 부른다.
6. 어느 방에 들어갈지 묻는다. 적는 방법은 이 폴더의 방들에 있다. 좋다고 하면 같은 방법으로 적는다.
<!-- room -->
## 방 추가하기

1. 무엇을 위한 방인지, 이름, 들어갈 사람을 묻는다. 방 이름은 채팅의 제목이기도 하다. 짧게 짓고, 다른 방의 이름과 겹치지 않게 한다.
2. 방 문서를 쓴다: 무엇을 위한 방인지, 누가 답하는지, 이름표의 모양, 그리고 이 한 줄: "카드에 없는 내용이 필요하면 먼저 seogo에서 읽는다."
3. `node_create`를 `dry_run=true`로 부른다: `type="{type}"`, `actor`는 자기 이름, 그리고
   - `fields`: {fields}
   - `docs`: 다음 문서의 글: {docs}
4. 이름, 사람, 문서를 보여 주고 묻는다. 좋다고 하면 `dry_run` 없이 똑같이 부른다. 그다음 `workspace_check`를 부른다.
5. 제목이 방 이름과 똑같은 채팅이 그 방의 채팅이다. 열어 줄지 묻는다. `seogo setup --open-chat "<방 이름>"`을 실행해 무엇을 할지 알리고, 좋다고 하면 `next`에 적힌 명령을 실행한다. seogo로 연결한 에이전트가 없으면 채팅은 사용자가 연다.
<!-- with-room -->
이 폴더에서는 방을 밝히고 쓴다. `room`에 지금 있는 방의 이름을 넣고, 방 준비 글에 `room_token`이 있으면 그것도 넣는다. 토큰이 없다고 하면 그렇게 알리고 멈춘다. 토큰을 묻지 않는다.
<!-- by-hand -->
여기서는 도구로 `{type}`을(를) 만들 수 없다. `seogo.toml`의 `[write] enabled`가 꺼져 있거나, 이 종류에 `write`가 있는 기록이 없다. 아래에서 `node_create`를 부르는 곳에서는 대신 파일을 이미 있는 것({where})과 같은 모양으로 쓴다. 먼저 보여 주고, 좋다고 하면 저장한다.
<!-- as-there -->
이미 있는 파일과 같게
<!-- no-type -->
이 폴더에는 이런 종류가 없다. 무엇이 들어 있는지는 `seogo.toml`에 있다. https://github.com/cellaxon/seogo/blob/main/docs/config.md 를 본다. 설정을 바꾸자고 하기 전에 무엇에 쓰고 싶은지 묻는다.
<!-- connect -->
## 이 PC를 세팅하고 에이전트 연결하기

1. `seogo setup`을 실행한다. 아무것도 바꾸지 않는다. `.seogo/setup.toml`이 없으면 그렇다고 알려 준다. 그때는 써 줄지 묻는다. https://github.com/cellaxon/seogo/blob/main/docs/config.md 를 본다.
2. "would"로 표시된 일을 하나에 한 줄씩 쉬운 말로 알린다. `clients`와 `schedule`의 명령은 이 폴더에서 온 것이다. 남이 만든 폴더라면 잘 살펴본다.
3. 좋다고 하면 답의 `next`에 적힌 명령(`seogo setup --apply --plan <코드>`)을 실행한다. 계획이 달라졌다고 하면 새 계획을 보여 주고 다시 묻는다.
4. `seogo doctor`를 실행하고 아직 살펴볼 것을 알린다.
5. "choose"로 표시된 일은 아직 연결한 에이전트가 없다는 뜻이다. `targets` 가운데 무엇이 이 폴더의 인물로 답할지, 지시문은 어느 말로 쓸지 묻는다. 그다음 `seogo setup --connect "<client>=<이름>" --lang <en 또는 ko>`를 실행해 그 계획을 보여 주고 3번으로 간다. `rooms`가 여럿 나오면 홈 채팅이 어느 방인지 묻고 `--home-room "<방>"`을 더한다. 연결하지 않겠다고 하면 `--connect none`을 쓴다. 그러면 다시 묻지 않는다.
6. 다른 에이전트를 연결하려면 그 프로그램의 본보기를 https://github.com/cellaxon/seogo/tree/main/adapters 에서 가져온다. 토큰이나 토큰이 든 주소가 필요한 단계는 사용자가 자기 터미널에서 한다. 어떤 명령을 실행하고 나온 것을 어디에 넣는지 알려 준다. 나온 것을 채팅에 가져오지 않는다.
7. 방금 연결한 에이전트에는 새 도구가 새 채팅에서만 보일 수 있다.
<!-- nightly -->
## 매일 커밋하기

git 저장소여야 한다. seogo는 자기가 쓴 파일만 커밋한다.

1. 몇 시에 할지, 원격 저장소에 푸시도 할지 묻는다. 푸시하면 이 PC 밖으로 나간다. 이 브랜치에서 아직 올리지 않은 커밋은 사람이 만든 것까지 모두 함께 올라간다. 이것을 알리고, 사용자가 원할 때만 한다.
2. 커밋만 할 때: `seogo.toml`의 `[commit.schedule]`에 `enabled = true`와 `at = "23:30"`을, `.seogo/setup.toml`의 `[schedule]`에 `commit_at = "23:30"`과 `runner = "server"`를 적는다. 그 시각에 서버가 켜져 있어야 한다. 서버는 바뀐 설정을 1분 안에 알아차리므로 다시 켜지 않아도 된다.
3. 푸시도 하거나 매일 요약을 받을 때: seogo로 연결한 에이전트가 있으면 `seogo setup --nightly push`(푸시 없이는 `commit`)를 실행해 계획을 보여 주고, 좋다고 하면 `next`에 적힌 명령을 실행한다. 없으면 에이전트 프로그램이나 운영체제의 예약 작업이 `seogo commit`, `seogo sync --push --yes`, `seogo summary`를 차례로 실행한다. 요약은 앞의 것이 실패해도 실행한다. 두 번 커밋하지 않도록 `[commit.schedule]`은 꺼 둔다. https://github.com/cellaxon/seogo/blob/main/docs/clients/scheduling.md 를 본다.
4. 바뀔 내용을 보여 주고, 묻고, 고치고, `seogo doctor`를 실행한다.
<!-- other-pc -->
## 다른 PC에서 쓰기

1. 폴더는 git으로 옮긴다. 원격 저장소가 있는지, 모두 커밋되고 푸시되었는지 본다(`seogo summary`가 알려 준다). 푸시하는 법은 주제 `care`에 있다.
2. 다른 PC에서 사용자가 seogo를 설치하고, 저장소를 복제하고, `seogo check`를 실행한 뒤, 터미널에서 `seogo setup --apply`를 실행한다.
3. 토큰은 옮기지 않는다. PC마다 새로 만든다. 베끼지도, 저장소에 넣지도 않는다.
4. 어느 에이전트를 연결할지는 PC마다 다시 고른다.
5. 각 PC에서 `seogo sync`를 실행하면 이 PC의 것을 커밋하고 다른 PC의 변경을 합친다. 처음에는 그렇게 알리고 묻는다.
<!-- about -->
## 서고가 무엇인지

자기 말로 두세 문장으로 설명하고, 무엇을 하고 싶은지 묻는다. 사실은 이렇다.

- 에이전트는 대화가 끝나면 배운 것을 잊는다. seogo는 규칙, 인물, 기억, 그 밖의 글을 한 폴더에 평범한 파일로 두고, 연결된 모든 에이전트에게 준다. 어느 프로그램을 쓰든 같다.
- 그래서 어느 대화든 같은 글에서 시작하고, 한 대화에서 알게 된 것이 다음 대화에 남아 있다.
- 방은 이야기하는 곳이다. 누가 있고 어떤 규칙을 따르는지 정해 둔다. 에이전트는 답하기 전에 그 방의 글을 받고, 그 방의 한 사람으로 답한다.
- 파일은 사용자의 것이다. 아무 편집기로나 읽고 고칠 수 있고, git을 쓰면 기록이 남고 다른 PC로 옮길 수 있다. seogo가 스스로 밖으로 보내는 것은 없다.
- 더 알고 싶어 하면: https://github.com/cellaxon/seogo
<!-- where -->
## 어디에 있는지

폴더는 `{root}`이다. 물은 것만 알려 준다.

{places}

이 PC에만 필요한 것(잠금, 쓰기 기록)은 `.seogo/local/`에 있고 git에 들어가지 않는다. 토큰은 폴더 밖에 있다.
<!-- where.type -->
- `{type}`: {where}
<!-- where.memory -->
- 기억: {where}
<!-- where.wiki -->
- 위키: {where}
<!-- where.resources -->
- 그림과 누군가에게 딸린 파일: 목록은 {where}
<!-- where.config -->
- 무엇을 읽고 누가 쓸 수 있는지: {where}
<!-- daily -->
## 하루하루 쓰기

사용자에게 맞는 것을 골라 보기 한두 개와 함께 자기 말로 알려 준다. 이렇게 부탁할 수 있다.

- "로고는 어떻게 하기로 했지?": 인물이 먼저 기억을 찾아본다.
- "회의는 화요일이라고 기억해 줘.": 적어 두면 다음 대화에도, 다른 프로그램에도 남아 있다.
- "소라, 어떻게 생각해?": 부른 사람이 답한다. 이름을 부르지 않으면 그 방에서 먼저 답하는 사람이 답한다.
- "세금을 잘 아는 사람을 추가해 줘.", "이사 준비 방을 만들어 줘.", "소라를 그 방에 넣어 줘.": 주제 `person`, `room`, `members`.
- "좀 더 공손하게 말해 줘.": 주제 `rules`.
- "오늘 무엇을 적었어?": `seogo summary`.

방마다 채팅이 하나씩 있고, 채팅의 제목은 방 이름과 같다.
<!-- members -->
## 누가 어느 방에 있는지

1. 보기: `node_get`을 `type="{type}"`, `fields=["{field}", "status"]`로 부르면 모두 나온다. 쉬거나 나간 사람은 참여하지 않는다.
2. 옮기기: `node_update`를 그 사람의 `id`, `dry_run=true`, `actor`는 자기 이름으로 부르고 `fields`에 `{field}`를 넣는다. {how}
3. 누가 어디로 가는지 한 줄로 알린다. 좋다고 하면 `dry_run` 없이 똑같이 부르고, 그다음 `workspace_check`를 부른다.
4. {first}
5. 이미 열린 채팅은 방을 다시 준비하기 전까지 예전 명단을 알고 있다. 그렇게 알려 준다.
<!-- members.list -->
방 번호의 목록을 통째로 넣고, 전의 목록을 대신한다. 방을 더할 때는 전의 방도 함께 적고, 옮길 때는 전의 방을 뺀다. 답의 `lists`에 더한 것과 뺀 것이 나온다.
<!-- members.one -->
값이 하나라서 한 사람은 한 번에 한 방에만 있다.
<!-- members.first -->
아무도 부르지 않았을 때 먼저 답하는 사람: 방을 `node_update`로 고치고 `{first}`에 번호를 답할 차례대로 적는다. 그 방에 있는 사람만 된다.
<!-- members.first-none -->
아무도 부르지 않았을 때 누가 먼저 답하는지는 이 폴더에서는 방의 기록에 없다. `seogo.toml`의 `[[bundles.cases]]`를 본다.
<!-- members.by-hand -->
## 누가 어느 방에 있는지

이 폴더에서는 도구로 바꿀 수 없다. 인물의 기록에 방을 적는 값이 없거나, 쓰기가 꺼져 있다. 이미 있는 파일({where})에 어떻게 적혀 있는지 본다. 바꿀 것을 먼저 보여 주고, 좋다고 하면 저장하고, `workspace_check`를 부른다.
<!-- rules -->
## 규칙과 말투

먼저 어느 것을 말하는지 알아본다.

- **한 사람의 말투**: {person} 카드는 모든 방에서 쓰인다.
- **모든 방의 규칙**: {common}
- **한 방의 규칙**: {attached}
- **새 규칙**: {new}

전의 줄과 새 줄을 보여 주고 누구에게 적용되는지 알린다. 좋다고 하면 적고 `workspace_check`를 부른다. 규칙은 짧게 쓴다. 에이전트가 첫 답을 하기 전마다 읽는다. 가끔만 필요한 규칙은 필요할 때 읽는 글로 둔다.

열린 채팅에는 방을 다시 준비한 뒤에 새 규칙이 들어간다.
<!-- rules.person -->
그 사람의 카드를 고친다. `node_update`의 `docs`에 그 줄만 바꾼 글 전체를 넣는다.
<!-- rules.person-file -->
그 사람의 파일({where})에서 카드의 그 줄만 고친다.
<!-- rules.new -->
도구로는 만들 수 없다. 규칙이 있는 곳({where})에 이미 있는 것과 같은 모양으로 하나 더한다. 그다음 붙인다. 한 방에는 위의 방법으로, 모든 방에는 `seogo.toml`의 방 묶음에서 `[[bundles.cases]]`마다 `rules`에 넣는다.
<!-- rules.common -->
규칙 {names}. {how}
<!-- rules.common-none -->
모든 방에 붙는 규칙은 없다. `seogo.toml`의 `[[bundles.cases]]`에 있는 `rules`를 본다.
<!-- rules.attached -->
방마다 목록이 있다. 방을 `node_update`로 고치고 `{field}`에 규칙 이름의 목록을 통째로 넣는다. 있는 규칙은 {names}이다. 방의 쓰임에 맞는 것을 권하고 까닭을 짧게 말한다.
<!-- rules.attached-file -->
방마다 목록 `{field}`이(가) 있다. 방의 파일({where})에서 고친다. 있는 규칙은 {names}이다. 방의 쓰임에 맞는 것을 권하고 까닭을 짧게 말한다.
<!-- rules.attached-none -->
이 폴더의 방에는 따로 목록이 없다. 어느 방이 어떤 규칙을 받는지는 `seogo.toml`의 `[[bundles.cases]]`에 있다.
<!-- rules.tool -->
글은 `node_update`로 고친다(`type="{type}"`, `docs`에 {docs}).
<!-- rules.file -->
글은 파일({where})에서 고친다.
<!-- memory -->
## 기억

- 다시 필요할 것만 적는다: 결정, 약속, 사용자의 취향, 바뀐 사실. 모든 대화를 적지는 않고, 비밀번호나 토큰은 절대 적지 않는다.
- 찾기: `memory_search`에 낱말을 넣거나, 한 사람의 것은 `memory_list`로 본다.
- 적기: 이미 있는지 먼저 찾는다. 그다음 `memory_add`에 그 사람의 `id`와 한 줄에 한 가지 사실을 실제 날짜로 적는다. 무엇을 적었는지 한 줄로 알린다.
- 틀렸거나 지난 것: 기억의 `id`로 `memory_update`를 부른다. 이제 쓰지 않을 것: 까닭을 적어 `memory_forget`을 부른다. 원래 글은 파일에 남는다. 비밀이 적혀 있었다면 그렇게 알린다. 그때는 파일과 git에서 손으로 지워야 한다.
- 기억은 한 사람의 것이지만 다른 사람도 찾을 수 있다.
<!-- memory.none -->
## 기억

이 폴더에서는 기억을 적을 수 없다. `seogo.toml`에 쓸 수 있는 `[memory]`가 없다. 쓰고 싶은지 묻고, 바꿀 것을 먼저 보여 준다: https://github.com/cellaxon/seogo/blob/main/docs/config.md
<!-- personal -->
## 인물에게 기록에 없는 개인적인 것을 물었을 때

사는 곳이나 좋아하는 음식처럼 적혀 있지 않은 것을 물으면 어떻게 할지는 규칙 하나가 정한다. {now}

1. 셋 가운데 어느 것이 좋은지 묻는다. 프로필에 맞게 정해서 답하고 기억해 두기(`invent`, 지어낸 인물을 위한 방식), 정하기 전에 사용자에게 묻기(`ask`), 모른다고 말하기(`unknown`). 실제 사람이면 `unknown`을 권한다. 실제 사람에 관한 것은 지어내면 안 된다. `invent`는 기억을 적을 수 있는 폴더에서만 된다.
2. {how} 글은 아래에서 고른 것을 그대로 쓴다.
3. `seogo.toml`의 `[memory]`에 `allowed_tags`가 있으면 `personal`을 더한다.
4. 몇몇 방에서만 쓰고 싶어 하면: 방 묶음의 `rules`에서 이 규칙을 빼고 그 방들에만 붙인다(주제 `rules`).

{memories}

{texts}
<!-- personal.kept -->
이렇게 정한 것만 모아 보기: `memory_list`를 `tag="personal"`로 부른다. 한 사람의 것은 `id`도 넣는다. 지우기: 무엇을 지울지 보여 주고, 좋다고 하면 하나씩 `memory_forget`을 부른다.
<!-- personal.not-kept -->
이 폴더에는 아무것도 적을 수 없어서 아래 글에 `invent`가 없다. 기억을 켜면(주제 `memory`) 다시 고른다. 그때는 다른 두 글도 달라진다.
<!-- personal.there -->
지금은 규칙 `{name}`에 적혀 있다.
<!-- personal.missing -->
이 폴더에는 아직 그런 규칙이 없다.
<!-- personal.change -->
규칙 `{name}`의 글을 바꾼다. {how}
<!-- personal.add -->
규칙이 있는 곳({where})에 `personal`이라는 규칙을 이미 있는 것과 같은 모양으로 더하고, `seogo.toml`의 방 묶음에서 `[[bundles.cases]]`마다 `rules`에 `personal`을 넣는다. 먼저 보여 주고, 좋다고 하면 저장하고, `workspace_check`를 부른다.
<!-- personal.no-rules -->
이 폴더의 방에는 붙는 규칙이 없다. 에이전트가 언제나 읽는 글(예: `AGENTS.md`)에 넣는다. 먼저 보여 주고, 좋다고 하면 저장한다.
<!-- care -->
## 안전하게 지키기

- **커밋되었나**: `seogo summary`가 무엇을 적었는지, 커밋되고 푸시되었는지 알려 준다. `seogo commit`은 seogo가 쓴 것을 커밋한다. 먼저 알리고 한다. 매일 저절로 하려면 주제 `nightly`를 본다.
- **푸시되었나**: 푸시하면 커밋이 이 PC 밖으로 나간다. `seogo sync`는 커밋하고 다른 PC의 변경을 합치므로 처음에는 이것도 먼저 묻는다. 그 답의 `push_plan`에서 어디로 무엇이 가는지 보여 준다. 푸시는 다른 일의 허락에 묻어 가지 않고 따로 허락받는다. 좋다고 하면 `seogo sync --push --plan <코드>`를 실행한다. 보여 준 것만 나간다.
- **되돌리기**: 어느 변경인지 말하고 보여 준다(그 파일의 `git diff`나 `git log -p`). 좋다고 하면 처음과 같은 도구로 전의 글이나 값을 다시 적는다. 그래야 그 뒤에 바뀐 것이 남는다.
- **괜찮은가**: `workspace_check`는 파일을, `seogo doctor`는 이 PC를 살핀다.
- **새 버전**: 지금은 {version}이다. 릴리스는 https://github.com/cellaxon/seogo/releases 에 있다. seogo가 스스로 새 버전을 찾지는 않는다. 설치와 서버 다시 켜기는 사용자가 자기 터미널에서 한다.
<!-- photos -->
## 인물 사진

{now}

**다음 할 일:** {next}

한 번에 하나씩 묻는다. "건너뛰기"라고 하면 다음 단계나 다음 사람으로 가고, 이 채팅에서는 다시 묻지 않는다. 언제든 그만두어도 되고, 다른 단계를 먼저 해도 된다. 한 단계가 끝날 때마다 이 주제를 다시 읽는다. 무엇이 되어 있고 무엇이 남았는지를 폴더를 보고 알려 준다. 쓰는 도구를 부를 때는 `dry_run`이라도 언제나 `actor`=자기 이름을 넣는다.

**파일.** 사용자가 이 작업 폴더의 `{folder}/<이름>/`에 사람마다 폴더를 하나씩 두고 넣는다. seogo는 그림을 만들지도, 형식을 바꾸지도 않는다.
- 지어낸 인물: 사용자가 쓰는 그림 프로그램에 넣을 설명문을 카드를 보고 써 주겠다고 하고, 레퍼런스의 경로를 알려 준다. 나온 그림은 사용자가 폴더에 넣는다.
- 실제 사람: 이미 가진 사진만 등록한다. 만들자고 권하지 않는다.
- 미성년자로 보이는 인물의 노출 있는 그림은 돕지 않는다.

**대표 사진**은 그 사람을 보여 주는 한 장이다. 파일에 번호를 붙여 보여 주고 번호 하나를 묻는다. 그 번호가 좋다는 답이다. `resource_register`를 그 사람의 `id`, `kind="{portrait}"`, `{portrait_file}`=그 파일로 부른다. 바꿀 때도 똑같이 한다. 전의 것은 보관되고, `resource_update`에 그 `id`와 `status="active"`를 넣으면 돌아온다.

**레퍼런스**는 그림 프로그램으로 새 그림을 만들 때 그 프로그램에 보여 주는 그림이다. 얼굴, 전신, 옷 같은 것이다. 새 그림을 만들 사람에게만 필요하니 새 그림을 만들 생각이 있는지(사진을 찍는 일이 아니다) 먼저, 모두에 대해 한 번만 묻는다. 그다음 번호를 하나나 여럿 묻는다. 하나마다 `resource_register`를 `kind="{reference}"`, `{reference_file}`=그 파일로 부르고 `text`에 무엇이 보이는지 적는다.

**추가 사진**은 나머지 모두다. 파일은 있던 자리에 그대로 있다.
1. `resource_register`를 `id`, `kind="{photo}"`, `path`=그 사람의 폴더, `dry_run=true`로 부른다. 몇 장인지(`would_register`)와 크기(`size`)를 알리고 묻는다. 대표 사진과 레퍼런스가 그 안에 있어도 된다.
2. {git}
3. 좋다고 하면 `dry_run` 없이 똑같이 부른다. `left`가 0보다 크면 한 번 더 부른다.
4. 장면으로 찾고 싶어 하면 `resource_update`에 `ids`와 `fields`를 넣는다. 또는 1에서 `{folder}/<이름>/*카페*` 같은 모양과 `fields`를 함께 쓴다.{lists}

**언제든**: 한 장 보여 주기는 `resource_list`(`id`, `kind="{photo}"`, `pick=1`, 장면은 `where`). 목록에서 빼기는 `resource_delete`이고 파일은 남는다.
<!-- photos.settings -->
## 인물 사진

`seogo.toml`에 사진을 적을 곳이 아직 다 있지 않다. 지금 있는 것: {there}. 무엇이 더해지는지 한 문장으로 알린다: 사람마다 대표 사진 하나, 새 그림을 만들 때 보는 레퍼런스, 추가 사진. 좋다고 하면 `[resources]`의 `kinds`에 이미 있는 것과 같은 모양으로 넣는다(`[resources]`가 없으면 `registry = "resources.jsonl"`도 함께).

```toml
{kinds}
```

이미 같은 일을 하는 종류는 이름을 그대로 둔다. 대표 사진으로 쓰는 종류가 있으면 새로 더하지 않고 그것에 `single = true`를 넣는다. 같은 이름의 목록(`[[resources.catalogs]]`)이 있으면 그 이름을 먼저 바꾼다. 그다음 `workspace_check`를 부르고 이 주제를 다시 읽는다.
<!-- photos.git-apply -->
{n}장을 git에 넣지 않는 규칙은 이미 `.seogo/setup.toml`에 있다. 사용자가 터미널에서 `seogo setup --apply`를 한 번 실행하는 일만 남았다(아무것도 붙이지 않은 `seogo setup`은 바뀔 것을 보여 주기만 한다). `seogo commit`은 지금도 이 파일들을 넣지 않는다. 한 줄로 알리고 다음 할 일로 간다.
<!-- photos.portraits -->
- 대표 사진: {value}
<!-- photos.references -->
- 레퍼런스: {value}
<!-- photos.extra -->
- 추가 사진: {value}
<!-- photos.gone -->
- 등록했지만 이 PC에 없음: {value}
<!-- photos.waiting -->
- 아직 등록하지 않음: {value}
<!-- photos.git-wrong -->
- git: {value}
<!-- photos.all -->
모두 있음
<!-- photos.without -->
{of}명 가운데 {n}명 있음. 없는 사람: {names}
<!-- photos.more -->
{names} 외 {n}
<!-- photos.count -->
{n}장({people}명)
<!-- photos.folder -->
`{folder}`: {n}장, {size} ({names})
<!-- photos.off -->
여기서는 쓰기가 꺼져 있어(`seogo.toml`의 `[write] enabled`) 등록할 수 없다.
<!-- photos.next-git -->
git이 `seogo.toml`에 적힌 것과 다르게 하고 있다. 위의 내용을 쉽게 설명하고 고치겠느냐고 묻는다.
<!-- photos.next-portrait -->
{name}의 대표 사진.
<!-- photos.next-reference -->
{name}의 레퍼런스. 새 그림을 만들 생각이 있을 때만 필요하다. 아니라고 하면 모두 건너뛴다.
<!-- photos.next-extra -->
아직 등록하지 않은 추가 사진.
<!-- photos.next-done -->
빠진 것이 없다. 더하거나 바꿀 것이 있는지 묻는다.
<!-- photos.no-git -->
이 폴더는 git 저장소가 아니다. 파일은 이 PC에만 있으니 백업을 해 두라고 알린다.
<!-- photos.git-ask -->
처음 등록하기 전에 git에 넣을지 한 번만 묻는다. 넣지 않기를 권한다. git은 지운 것까지 모두 영원히 갖고 있기 때문이다. 넣지 않으면 다른 PC로 가지 않고 백업도 따로 해야 한다고 한 줄로 알린다(`[resources.mirror]`로 다른 드라이브에 복사할 수 있다). 답은 `seogo.toml`의 종류 `{photo}`에 적는다. 넣지 않으면 `local_only = true`, 넣으면 `local_only = false`. 넣지 않을 때는 `.seogo/setup.toml`에도 `[[resources.tracking]]`과 그 아래 `path = "{folder}/**"`, `store = "exclude"`를 더한다. 그때부터 `seogo commit`은 넣지 않는다. `git add`도 넣지 않게 하려면 사용자가 터미널에서 `seogo setup --apply`를 실행한다. 바뀔 것을 먼저 보여 주고 물어본다. `--apply` 없이 실행하면 보여 주기만 하고, 그 밖의 옵션은 없다.
<!-- photos.git-out -->
git에 넣지 않는다. 다른 PC로 가지 않고 백업도 따로 해야 한다.
<!-- photos.git-in -->
다음 커밋에 git에 들어간다.
<!-- photos.import -->
5. 다른 프로그램이 만드는 목록({lists}): `resource_register`에 `catalog`=그 이름, `kind="{photo}"`를 넣고 `id` 없이 부르면 거기 적힌 것을 등록한다. 파일과 목록은 그대로다.
<!-- keeper -->
## 서고 관리자

{now}

관리자는 서고에 대한 질문에 답하고, 사용자를 대신해 서고를 고친다. 어느 인물이나 맡을 수 있다. 맡아도 그 사람의 파일은 바뀌지 않는다. 말투와 하던 일이 그대로다.

1. 누가 누구에게 넘기는지, 새 관리자의 말투와 일은 그대로라는 것을 알린다.
2. {how}
3. 다음 답부터 새 관리자가 맡는다. 앞의 관리자를 그대로 둘지(이것을 권한다), 쉬게 할지, 내보낼지 묻는다(주제 `person`).
4. 돌려받는 것도 같다. 쉬고 있으면 먼저 깨우고, 나갔으면 먼저 다시 부른다.

관리자는 다른 사람이 맡기 전에는 나갈 수 없다.
<!-- keeper.is -->
지금 관리자는 {name}이다.
<!-- keeper.nobody -->
정해진 관리자가 없거나, 정해진 사람이 지금은 맡을 수 없다. 그동안은 그 방에서 먼저 답하는 사람이 맡는다.
<!-- keeper.tool -->
`workspace_keeper`를 새 관리자의 `id`, `actor`는 자기 이름, `dry_run=true`로 부른다. 보여 주고, 좋다고 하면 `dry_run` 없이 똑같이 부른다.
<!-- keeper.file -->
이 폴더에는 `workspace_keeper`를 쓸 수 있는 역할이 없다. 좋다고 하면 `seogo.toml`의 `[persona]`에 `keeper = "<번호>"`를 적고 `workspace_check`를 부른다.
<!-- change -->

## 고치기, 쉬게 하기, 내보내기

언제나 `dry_run=true`로 먼저 부르고, 좋다고 하면 그것 없이 부른다.

- 이름, 역할, 글 고치기: `node_update`에 `fields`나 `docs`를 넣는다. 글은 통째로 보낸다. {renamed}
- 쉬게 하기: `node_suspend`, 다시 깨우기: `node_resume`. 쉬게 할 수 없는 종류도 있다.
- 내보내기, 방 닫기: `node_end`에 `reason`을 적는다. 파일과 기억은 남고, `node_restore`로 되돌아온다. 답이 확인을 요구하면 무엇이 필요한지 사용자에게 알린다. 대신 확인하지 않는다.
<!-- change.by-hand -->

## 고치기, 쉬게 하기, 내보내기

여기서는 도구로 할 수 없다. 파일({where})에서 무엇을 바꿀지 먼저 보여 주고, 좋다고 하면 저장하고, `workspace_check`를 부른다.

- 글 고치기: 그 파일에서 고친다. {renamed}
- {how}
<!-- change.log -->
나머지는 `{file}`의 끝에 새 줄을 더한다. 이미 있는 줄과 같은 모양으로 오늘 날짜와 같은 `id`를 쓰고, `{field}`에는 다음을 쓴다: {ops}. 전의 줄은 고치지 않는다.
<!-- change.log-update -->
{op}(바뀌는 필드만)
<!-- change.log-suspend -->
{op}(쉬게 하기)
<!-- change.log-end -->
{op}(내보내기나 닫기, `reason`도 적는다)
<!-- change.files -->
이름이나 역할을 바꾸기, 쉬게 하기, 내보내기는 이미 있는 파일에 적힌 방법대로 한다.
<!-- change.person -->
이름을 바꾸면 카드와 자세한 글의 제목, `aliases`에 있는 이름도 함께 고친다. 기억은 그 사람에게 그대로 남는다.
<!-- change.room -->
이름을 바꾸면 채팅의 제목도 바꿔야 한다. 이것은 사용자가 그 프로그램에서 한다. `seogo doctor`는 두 이름이 거의 같을 때만 알려 준다. 닫기 전에 누가 있는지 알린다. 그 방의 카드에 관리자가 나오면 먼저 다른 방에 나오게 한다. 어느 방인지는 `seogo.toml`의 `[[bundles.cases]]`에 있는 `keeper = true`가 정한다.
