# Edwin Skills 규칙

Edwin의 동작을 넓히는 단위는 skill입니다. 코어(이 저장소)는 실행 엔진·도구·안전 정책을 제공하고, skill은 "무엇을 어떻게 할지"를 데이터로 정의합니다. 일반판에서는 코어를 다시 빌드하지 않고 폴더만 추가해 배포합니다. [조직별 배포판](editions.md)은 선택한 스킬과 정책을 설치 프로그램에 포함합니다. 배포판의 공식 스킬은 개인 폴더로 덮어쓸 수 없으며 변경 시 다시 빌드합니다.

형식은 [Agent Skills](https://agentskills.io) 표준(`SKILL.md` + frontmatter `name`/`description`)을 따르고, Edwin 전용 필드는 `edwin:` 블록 하나에 모읍니다. 그래서 같은 skill을 Claude Code 등에서 열어 작성하고 점검할 수 있습니다.

## 1. 폴더 구조

```
room-booking-status/          # 폴더 이름 = name
  SKILL.md                    # 필수
  references/*.md             # 선택: 모델이 필요할 때 read_skill_file로 읽는 참고 자료
  guide.json                  # kind: guide일 때 필수: 단계별 가이드 정의
```

- `scripts/` 등 실행 파일은 v1에서 무시합니다. skill은 코드를 실행하지 않습니다.
- 크기 제한: `SKILL.md` 64 KiB, 그 외 파일 각 256 KiB, 폴더당 파일 50개. 텍스트(UTF-8)만 읽습니다.

## 2. SKILL.md

```markdown
---
name: room-booking-status
description: 사내 포털에서 회의실 예약 현황과 빈 회의실을 조회한다. 회의실, 예약 현황, 빈 회의실을 물을 때 쓴다.
edwin:
  title: 회의실 예약 현황
  kind: agent
  category: 사내 포털
  version: 1.0.0
  owner: 사내도구팀 (#edwin-skills)
  match: ["회의실", "(예약|현황|비어|빈)"]
  examples:
    - 이번 주 회의실 예약 현황 알려줘
    - 내일 오후 3층 빈 회의실 찾아줘
  tools: [browser.read]
  sites: [portal.corp.example.com, "*.corp.example.com"]
  start: https://portal.corp.example.com/rooms
---

# 회의실 예약 현황 조회

1. `start` 페이지에서 날짜 선택기로 요청한 날짜를 고른다.
2. ...

층별 회의실 코드는 references/rooms.md를 읽는다.
```

### 표준 필드

| 필드 | 필수 | 규칙 |
|---|---|---|
| `name` | O | `^[a-z0-9][a-z0-9-]{0,63}$`, 폴더 이름과 같아야 함. skill의 id |
| `description` | O | 1024자 이하. **무엇을 하고 언제 쓰는지** 둘 다 적음. LLM 라우터가 이것만 보고 고름 |

### `edwin:` 필드

| 필드 | 기본값 | 규칙 |
|---|---|---|
| `title` | `name` | 런처 검색 결과와 "할 일" 줄에 보이는 한국어 이름. 런처 검색에서 가장 크게 반영되므로 사용자가 입력할 만한 단어를 넣음 |
| `category` | 없음 | 런처의 스킬 목록에서 묶어 보여 줄 분류(예: `사내 포털`, `GitHub`). 1~40자, 앞뒤 공백은 지움. 비었거나 길면 오류. 런처 검색어로도 쓰임 |
| `kind` | `agent` | `agent`: LLM이 도구로 수행. `guide`: `guide.json`을 단계별 가이드로 실행(LLM 불필요) |
| `version` | 없음 | semver. 같은 `name`이 여러 곳에 있을 때 표시용 |
| `owner` | 없음 | 문의처. 오류 표시에 함께 보여 줌 |
| `match` | `[]` | 정규식 목록(대소문자 무시), **모두** 맞으면 LLM 없이도 이 skill을 고름. 비우면 LLM 라우팅으로만 선택됨. 빈 문자열에도 맞는 식(`.*`, `a|`)은 오류. 영어 단어는 `(^\|[^a-z])repo([^a-z]\|$)`처럼 경계를 둬 `report` 같은 다른 단어에 맞지 않게 함(`\b`는 한글 조사 앞에서 경계가 아님) |
| `examples` | `[]` | 이 skill로 가야 하는 요청 예시. 라우터 프롬프트에 넣고, 검증 시 `match`가 모두 맞는지 확인(안 맞으면 오류). `kind: guide`에서 안내 요청 단어가 없는 예시는 경고만 함 |
| `tools` | 적지 않으면 `browser.read` | 쓸 수 있는 도구 묶음(3절). 목록 밖 도구는 모델에게 주지 않음. 빈 목록(`tools: []`)은 `kind: agent`에서 오류 |
| `sites` | `[]` | 모델이 `navigate`로 갈 수 있는 호스트. `*.`로 하위 도메인 허용. 비우면 모든 http/https |
| `start` | 없음 | 첫 페이지. http/https만 |
| `confirm` | `default` | `strict`: 모든 클릭·Enter·입력 전에 확인. 코어 기준보다 **느슨하게는 못 함** |

알 수 없는 `edwin.*` 필드는 오류로 처리합니다(오타가 조용히 무시되지 않도록).

### 본문

- 모델에게 주는 작업 지시입니다. 코어 시스템 프롬프트 뒤에 `## Skill: <title>` 절로 붙습니다.
- 절차, 사이트 구조, 결과 형식을 씁니다. 길면 `references/`로 빼고 "언제 무엇을 읽을지"만 본문에 둡니다.
- `kind: guide`면 본문은 모델에게 가지 않습니다(가이드는 LLM 없이 실행).

### guide.json

`kind: guide`일 때 단계 정의입니다. 형식은 README의 ‘단계별 가이드’ 절(`start`, `capture`, `steps`)과 같습니다. `"surface": "desktop"`이면 웹 페이지 대신 Windows 화면에서 안내합니다(예: `crates/edwin-core/src/skill/builtin/opencode-start/guide.json`). 이때 `start`, `capture`, `page`, `goto`와 웹 조건(`url`, `exists`, `filled`, `checked`, `present`, `text`)은 오류이고, 웹 가이드에서 데스크톱 항목을 써도 오류입니다. 데스크톱 `target`에는 `window`가 필요하고(전체 화면을 뒤지지 않도록), `name`·`title` 정규식은 Rust 문법으로 검사합니다. `open`은 정해진 이름(`terminal`, `powershell`, `env-vars`, `system-properties`, `disk-management`, `device-manager`, `services`, `task-manager`, `explorer`, `control-panel`)이나 `ms-settings:페이지`만 받습니다. skill은 다른 프로그램을 실행할 수 없습니다. `id`, `title`, `summary`, `match`는 frontmatter의 `name`, `title`, `description`, `match`로 채우므로 적지 않습니다. `edwin.start`를 쓰면 `guide.json`의 `start`보다 우선합니다.

`page`, 조건의 `url`, `capture`의 `url`은 JavaScript 정규식이며 불러올 때 문법을 검사합니다(전방·후방 탐색은 허용). 역참조(`\1`, `\k<name>`)와 `[^]`처럼 JavaScript에만 있는 문법은 나머지 부분만 검사하고 경고로 알립니다(브라우저에서 잘못된 식은 맞지 않는 것으로 처리). 아무 항목도 없는 조건(`{}`)은 오류입니다. `goto`에 넣는 캡처 값은 URL 인코딩되고, 결과 주소의 호스트가 `start`와 다르면 이동하지 않습니다.

## 3. 도구 묶음

| 묶음 | 내용 |
|---|---|
| `browser.read` | 브라우저 도구 전부. 결과가 남는 동작은 묻지 않고 **거부**하고, 모델에게 사용자가 직접 하라고 안내하게 함 |
| `browser` | 브라우저 도구 전부. 결과가 남는 동작은 코어 승인 게이트를 거침. 사용자가 설정에서 ‘웹 작업에서 변경 허용’을 켜야 하며, 기본(꺼짐)에서는 조회용으로 확인된 동작만 실행 |

`ask_user`는 항상 주고, `references/`에 파일이 있으면 `read_skill_file`(목록에 있는 그 skill의 파일만)도 줍니다. `tools`를 적지 않으면 `browser.read`로 보고, `browser`가 없는 목록도 읽기 전용입니다. `kind: agent`에서 `tools: []`는 오류입니다. 셋업·Actions 조회 같은 기존 작업은 아직 도구 묶음으로 열려 있지 않아 `tools`에 쓸 수 없습니다.

## 4. 코어가 강제하는 것 (skill이 바꿀 수 없음)

- 결과가 남는 동작(보내기·게시·제출·구매·삭제) 전 확인. `confirm`은 강화만 가능
- 비밀번호·인증 코드·카드 번호 입력 금지, http/https 외 주소 금지
- 페이지 글은 데이터로 취급. skill 본문은 지시로 따르되, 코어 규칙과 충돌하면 코어 규칙이 우선한다고 시스템 프롬프트에 명시
- `sites`는 모델이 직접 하는 `navigate`에만 적용합니다. 로그인 SSO처럼 사이트가 다른 호스트로 보내는 것은 허용하되, 목록 밖 호스트에서 결과가 남는 동작은 항상 확인받고 "이 사이트는 다시 묻지 않기"를 주지 않습니다
- 턴 수, 도구 결과 길이, 스크린샷 보존 한도는 코어 값을 씁니다

## 5. 로딩

### 위치와 우선순위

뒤에 오는 곳이 같은 `name`을 덮어씁니다.

1. 내장: `crates/edwin-core/src/skill/builtin/<name>/` (바이너리에 포함, `skill/mod.rs`의 `BUILT_IN`에 `guide`/`agent`로 등록. 내장 skill은 `references/`를 쓸 수 없음)
2. 팀: 설정 ‘팀 스킬 폴더’(`skillDirs`)의 폴더들, 적은 순서대로
3. 예전 가이드: `<설정 폴더>/guides/*.json`을 `kind: guide` skill로 읽음
4. 개인: `<설정 폴더>/skills/` (런처에서 `>스킬 폴더 열기`)

설정 ‘끌 스킬 이름’(`disabledSkills`)에 있는 `name`은 불러오지 않습니다. 각 폴더에서는 `SKILL.md`가 있는 하위 폴더만 skill로 봅니다.

### 검증

skill별로 검증하고, 실패한 skill만 빼고 나머지는 씁니다. 오류는 런처의 빈 입력창과 `/` 스킬 목록 아래 ‘확인이 필요한 스킬’에 `경로: 이유 (owner)`로 보여 줍니다.

- frontmatter 파싱, 필수 필드, `name` 형식과 폴더 이름 일치
- `match` 정규식 컴파일, `examples`가 있으면 모두 `match`에 맞는지. `kind: guide`의 예시가 안내 요청 단어 검사(아래)를 통과하지 못하면 skill은 쓰되 “규칙으로는 이 가이드가 골라지지 않는다”는 경고를 오류 목록에 보여 줌(LLM 라우터로는 골라질 수 있음)
- `tools`가 알려진 묶음인지, `start`·`sites` 형식
- `kind: guide`면 `guide.json`이 기존 가이드 검증을 통과하는지
- 크기·파일 수 제한. 심볼릭 링크인 `SKILL.md`는 읽지 않음

팀·개인 skill이 같은 이름의 내장 skill을 대체할 때와 위의 경고도 오류 목록에 알림으로 함께 보여 줍니다(skill은 정상적으로 쓰임).

### 고르는 순서

1. 런처 검색에서 직접 고름: 입력하는 대로 `title`, `name`, `category`, `description`, `examples`, 사이트에서 skill을 찾음(여러 단어는 모두 맞아야 함. 한글은 글자를 조합하는 중에도 찾고, `title`은 초성 `ㅈㅈㅅ`으로도 찾음). 가이드는 고르면 바로 시작함. agent skill은 고르면 요청이 그 skill로 고정되고, 이어서 적은 요청을 해석 없이 그 skill로 바로 실행함(아래 2~4를 거치지 않음). 내장 작업(셋업·Actions 조회·웹 작업)도 같은 목록에서 같은 방식으로 고름
2. 규칙: `match`가 맞는 skill을 개인 > 팀 > 내장 순으로 찾음. `kind: guide`는 배우려는 요청이어야 함
   - 안내 요청 단어: 가이드, 튜토리얼, tutorial, guide, 가르쳐, 배우/배워, 익히, 어떻게, 방법, “…는 법”, “법 알려”, how to, 따라 하
   - “…하는 거 알려”, “안내해”는 GitHub 맥락 단어(github, 깃허브, 깃헙, git, repo, 저장소, 리포지토리, 레포, pages, actions, workflow, 워크플로)가 함께 있을 때만 안내 요청으로 봄
   - 단, 할 일을 시키는 단어가 있으면 규칙으로 가이드를 고르지 않고 LLM 라우터로 넘김: 실패, 모아, 요약, 조회, 찾아, 검색해, 정리해, 빌드해, 빌드할 수, 분석해. 목록, 내역, 현황은 “보는 법”, “방법”처럼 방법을 묻지 않을 때만 막음(“Actions 실행 내역 보는 법”은 가이드)
   - “알려줘”만으로는 안내 요청으로 보지 않음(“실패한 Actions 알려줘”는 조회)
   - 내장 GitHub 가이드는 ‘웹사이트’, ‘자동화’ 같은 일반 단어만으로는 고르지 않고 GitHub 맥락 단어가 함께 있어야 함(“네이버 웹사이트에서 예약하는 방법”, “엑셀 자동화하는 방법”은 해당 없음). 팀 가이드도 일반 단어를 쓸 때는 `일반단어.*맥락|맥락.*일반단어`처럼 맥락을 함께 요구하는 것이 좋음
3. LLM 라우터(설정에서 켰을 때): 기존 작업과 함께 skill 목록(`name`, 종류, `title`, `description`, `examples`)을 주고 고르게 함
4. LLM이 없거나 실패하면 내장 규칙(Actions 조회, 웹 작업, 셋업)

규칙이 먼저인 이유: `match`는 모두 맞아야 하는 좁은 조건이라 맞으면 LLM 호출 없이 바로 정해도 됩니다.

## 6. 코드 위치

- `crates/edwin-core/src/skill/mod.rs`: 형식, 검증, 불러오기(`catalog`), 규칙 선택(`find_for_request`)
- `crates/edwin-core/src/skill/search.rs`: 런처 검색(`SkillIndex`: 메모리에 둔 목록, 점수, 초성·조합 중 한글 맞추기, 사용 빈도)
- `crates/edwin-core/src/jobs.rs`: 요청 해석 순서, 직접 고른 skill 실행(`submit_with`), `run_skill`(guide → 가이드 실행, agent → 웹 작업)
- `crates/edwin-core/src/browser_job.rs`: skill 절이 붙은 시스템 프롬프트, `read_skill_file`, `gate`(sites, 읽기 전용, strict)
