# 조직별 Edwin 설치 파일 만들기

Edwin 저장소 하나로 Windows용 NSIS 설치 파일을 조직별로 만듭니다. 일반 사용자는 자기 조직의 `Setup.exe` 하나를 받아 설치합니다. 조직별 저장소나 공유 폴더에 연결할 필요가 없습니다.

## Edwin Builder로 제작하기

![플랫폼개발팀 배포판에서 전사 공통 가이드와 팀 스킬을 선택한 화면](edwin-builder.png)

[Windows 빌드 환경](../README.md#빌드)을 준비하고 저장소 루트에서 `pnpm install`을 한 번 실행합니다. 이후 `pnpm builder`로 열거나 아래 방법으로 제작 담당자용 실행 파일을 만듭니다.

```powershell
cargo build --release -p edwin-studio
New-Item -ItemType Directory -Force -Path dist
Copy-Item -LiteralPath target/release/edwin-studio.exe -Destination dist/Edwin-Builder.exe
```

`dist/Edwin-Builder.exe`는 **저장소 안에 두고** 실행하세요. 빌더 PC에는 소스와 빌드 도구가 있어야 합니다. 일반 사용자에게는 완성된 `Setup.exe`만 전달합니다.

1. **작업 폴더**에서 조직 폴더를 모아 둔 상위 경로를 고릅니다. 처음에는 이 저장소의 `editions`가 열립니다. 왼쪽 트리는 첫 번째 상위 조직 기준으로 표시합니다.
2. 목록에서 조직을 고르거나 **새 배포판**에서 ID, 이름, 상위 조직을 입력합니다. 새 폴더는 바로 생성됩니다. 기존 조직은 덮어쓰지 않습니다.
3. **스킬 구성**에서 자물쇠가 붙은 상위 스킬을 확인하고 이 조직의 스킬을 선택합니다. **스킬 가져오기**는 선택한 `SKILL.md` 폴더의 배포 대상 파일을 현재 조직의 `skills`에 즉시 복사합니다. 체크를 풀어도 복사한 파일은 남습니다. 같은 이름의 상위 스킬을 대체하는 경우 미리보기에서 소유 조직을 확인하세요.
4. **배포판 설정**에서 표시 이름, 버전, 상위 ID, 연락처와 기능을 지정합니다. **보안 정책**에서 사내 모델과 허용 사이트 등을 설정합니다. 검증 오류가 있으면 패키지 영역에 원인이 표시되고 실행, 저장, 빌드가 잠깁니다.
5. **최종 구성 미리보기**로 상속 결과와 포함할 스킬 목록을 확인합니다. **설정 저장**은 현재 조직의 `edition.yaml`만 다시 작성합니다. 주석과 서식이 달라질 수 있어 직전 파일을 `edition.yaml.bak`에 보관합니다. 원본이 편집 중 변경되면 새로고침 후 다시 편집하세요.
6. 필요하면 **오프라인 설치**를 켜고 **설치 파일 만들기**를 누릅니다. 편집한 설정을 저장하지 않고 시험 빌드할 수도 있습니다. 이 경우 나중에 같은 구성을 재현하거나 검증하려면 편집 내용이 필요합니다. 빌드 중에는 창을 닫을 수 없습니다.
7. 완료 후 **결과 폴더 열기**로 `dist`에 생성된 파일을 확인합니다. **기존 설치 파일 검증**은 7-Zip으로 현재 편집 내용과 같은 버전의 패키지를 비교합니다. 인증서 서명은 별도입니다.

## 설치 없이 직원 화면 체험하기

오른쪽 위의 **직원 화면으로 실행**을 누르면 현재 조직의 편집 내용에 상위 조직 설정을 적용한 Edwin 입력창이 열립니다. 저장할 필요가 없고 설치 파일도 만들지 않습니다.

![플랫폼개발팀 직원 화면에서 전사 가이드와 팀 가이드를 확인하는 모습](employee-preview.png)

1. **플랫폼개발팀**을 선택하고 실행합니다. 입력창에 `/`를 입력하면 상속한 **회의록 작성 가이드**와 팀의 **출시 전 점검 가이드**가 보입니다. 원하는 가이드를 골라 Enter를 누르세요.
2. Esc로 숨긴 창은 Builder 왼쪽 아래의 **다시 열기**로 불러옵니다. 실행한 뒤 편집하거나 다른 조직을 선택해도 체험 중인 구성은 그대로입니다.
3. 입력창의 **체험 종료** 또는 Builder의 **종료**를 누릅니다. 팀 가이드의 체크를 풀고 다시 실행하면 전사 가이드만 보입니다. Builder를 닫아도 체험이 끝납니다.

체험마다 새 설정, 사용 기록, 개인 스킬 폴더와 브라우저 프로필을 사용합니다. 기존 Edwin의 전역 단축키와 Windows 자동 시작 설정은 유지됩니다. GitHub CLI 로그인과 환경 변수의 토큰, LLM 키, 추가 헤더 값은 가져오지 않습니다. 직접 입력한 토큰과 API 키는 메모리에만 두고, 정상 종료 시 체험 폴더를 정리합니다. 체험 중 만든 개인 가이드를 보관하려면 종료 전에 별도 폴더로 복사하세요.

**PC와 웹에서 수행한 작업은 실제로 적용됩니다.** 도구 설치, 빌드, 게시와 전송 결과는 체험을 종료해도 되돌아가지 않습니다. 설치와 업그레이드는 배포 전에 별도로 확인하세요.

## 명령줄에서 두 팀으로 시험하기

[빌드 환경](../README.md#빌드)을 준비한 뒤 Edwin 저장소 루트에서 실행합니다.

```powershell
pnpm install
pnpm edition validate platform
pnpm edition preview platform
pnpm edition build platform
pnpm edition build qa
pnpm edition verify platform
pnpm edition verify qa
```

| 결과 | 공통 스킬 | 팀 전용 스킬 |
|---|---|---|
| `dist/Edwin-platform-1.0.0-Setup.exe` | 회의록 작성 | 출시 전 점검 |
| `dist/Edwin-qa-1.0.0-Setup.exe` | 회의록 작성 | 결함 보고서 작성 |

마지막 두 명령은 선택 사항입니다. PATH에 등록된 7-Zip(`7z`)으로 설치 파일을 실행하지 않고 내부 앱을 읽어 앱 ID와 내장된 설정·스킬·참고 파일이 현재 소스와 일치하는지 확인합니다. 서명이나 실행 파일 전체의 무결성은 별도로 검증하세요.

두 예제는 LLM과 사내 계정이 없어도 사용할 수 있는 Windows 화면 가이드입니다. 설치 후 단축키 **Ctrl+Alt+Space**로 열고 `/`를 입력해 원하는 항목을 선택합니다. 가이드의 ‘다음’으로 진행합니다. 두 앱을 동시에 실행한다면 단축키를 다르게 설정합니다.

`pnpm edition`은 `cargo run --quiet -p edwin-builder --`를 줄인 명령입니다. 일반 Edwin은 기존 `pnpm build`로 계속 만들 수 있습니다.

## 사내에서 시작하기

조직 실명, 사내 주소, 업무 절차와 참고 문서는 접근 권한을 관리하는 사내 경로에 둡니다. 예제인 [company](../editions/company/edition.yaml)는 웹 기능을 명시적으로 금지하므로 웹 자동화용 조직은 새 루트에서 시작하세요.

```powershell
pnpm edition init corp --root D:\internal\editions
pnpm edition init team-a --root D:\internal\editions
```

`init`은 새 폴더에 `edition.yaml`과 빈 `skills` 폴더를 만듭니다. 이미 있는 조직을 덮어쓰지 않습니다.

```text
D:\internal\editions\
  corp\
    edition.yaml
    skills\room-status\
      SKILL.md
      references\rooms.md
  team-a\
    edition.yaml
    skills\release-review\
      SKILL.md
      guide.json
```

전사 공통 설정 예시입니다. 주소와 모델은 조직이 승인한 실제 값으로 바꿉니다.

```yaml
id: corp
name: Edwin 전사
version: 1.0.0
features:
  browser: true
  guide: true
  webTask: false
  github: false
policy:
  allowExternalLlm: false
  allowCustomEndpoint: false
  allowScreenshots: false
  allowPersonalSkills: false
  allowedSites: [portal.corp.example.com]
llm:
  baseUrl: https://llm.corp.example.com/v1
  model: internal-model
branding:
  support: 사내 업무자동화 담당자
skills: [room-status]
```

`corp/skills/room-status/SKILL.md`의 최소 예시입니다. 참고 문서가 필요 없다면 `references` 폴더는 생략합니다.

```markdown
---
name: room-status
description: 사내 포털에서 빈 회의실과 예약 현황을 확인합니다.
edwin:
  title: 회의실 예약 현황
  match: ["회의실", "예약|빈|현황"]
  tools: [browser.read]
  sites: [portal.corp.example.com]
  start: https://portal.corp.example.com/rooms
---

요청한 날짜와 시간에 비어 있는 회의실을 찾아 이름과 수용 인원을 표로 정리합니다.
```

팀 설정은 상위 조직에 추가할 것만 적습니다. [출시 전 점검 스킬](../editions/platform/skills/release-review)을 팀의 `skills/release-review` 폴더에 복사하면 예시 구성으로 빌드할 수 있습니다.

```yaml
id: team-a
name: Edwin A팀
version: 1.0.0
extends: [corp]
branding:
  organization: A팀
skills: [release-review]
```

```powershell
pnpm edition validate team-a --root D:\internal\editions
pnpm edition preview team-a --root D:\internal\editions
pnpm edition build team-a --root D:\internal\editions
```

사내 PC에서 설치 중 인터넷에 연결할 수 없고 WebView2가 없다면 `build` 명령에 `--offline`을 붙여 WebView2 설치 프로그램을 포함합니다. 빌드 PC에서 최초 다운로드가 필요할 수 있습니다. 이 옵션은 사용자의 앱 설치에 적용되며, 사내 사이트나 모델 서버 연결은 해당 업무를 실행할 때 필요합니다.

## 구성 규칙

- [스키마](../schemas/edition.schema.json)와 [스킬 작성 규칙](skills.md)을 참고하세요. `id`는 폴더와 일치하는 영문 소문자·숫자·하이픈 1~64자로 첫 글자에 하이픈을 쓸 수 없습니다. `name`은 앱에 표시됩니다. `version`은 Windows용 숫자 3개로 지정합니다.
- `extends`에는 같은 루트에 있는 상위 조직의 ID를 적습니다. 예를 들어 부문이 전사를, 사업부가 부문을, 개발실이 사업부를 상속하면 팀은 개발실 하나만 적어도 됩니다. 여러 부모는 왼쪽부터 상위 조직을 먼저 읽고 같은 조상은 한 번만 적용합니다. 순환 참조는 오류입니다.
- `skills`에는 **해당 조직 폴더에서 추가할 스킬 이름**만 적습니다. 상위 스킬을 바꿀 때는 같은 이름을 `skills`와 `overrides` 양쪽에 적습니다. 마지막 정의만 패키지에 들어갑니다. 하위 조직 스킬의 매칭 규칙을 먼저 검사합니다.
- 관리형 배포판의 공식 목록에는 선택한 조직 스킬만 표시합니다. 일반판 기본 스킬을 쓰려면 원하는 스킬 폴더를 복사한 뒤 이름을 추가하세요. `SKILL.md`, 가이드의 `guide.json`, `references/**/*.md`만 포함합니다. 폴더 내 링크와 Windows 정션은 거부합니다.
- 기능과 허용 여부의 기본값은 꺼짐입니다. 상위에서 생략한 항목은 하위에서 켤 수 있습니다. 상위에서 명시적으로 끈 항목은 하위에서 켤 수 없습니다. 정책과 스킬이 충돌하면 빌드를 중단합니다.
- `preview`에서 적용된 설정과 파일 목록을 확인하세요. `build`도 똑같은 검증을 수행합니다. 앱은 빌드 시 확정한 설정과 내용을 실행 파일에 포함합니다. 엔진 코드는 공유하며 배포판별로 Tauri 앱을 다시 빌드합니다. 스킬 변경 시 버전을 올려 새 설치 파일을 전달하세요. 설치 파일 이름에는 해당 조직의 `version`만 들어가므로, `dist`에 같은 이름의 파일이 있으면 7-Zip으로 내장 구성이 같은지 확인한 뒤에만 교체합니다. 상위 조직 변경 등으로 구성이 다르거나 확인할 수 없으면 빌드를 거부합니다.

## 기능과 정책

| 설정 | 적용 범위 |
|---|---|
| `features.repos` | 런처의 로컬 저장소 검색과 열기 |
| `features.setup` | 개발환경 셋업, 도구 설치와 빌드 업무 |
| `features.github` | GitHub 계정 연결과 Actions 실패 조회 |
| `features.browser` | Edwin 브라우저, 웹 스킬과 웹 가이드 |
| `features.webTask` | 스킬 지정 없이 자유롭게 웹 작업 실행. 브라우저와 LLM이 필요하며 사이트 목록 제한과 함께 사용할 수 없음 |
| `features.guide` | 단계별 가이드. Windows 화면 가이드는 브라우저 없이 사용 가능 |
| `features.recorder` | 웹 가이드 녹화. 브라우저, 가이드, 개인 스킬 허용이 필요하며 사이트 목록 제한과 함께 사용할 수 없음 |
| `policy.allowPersonalSkills` | 개인 폴더와 기존 개인 가이드 허용. 같은 이름의 공식 스킬은 교체할 수 없음 |
| `policy.allowedSites` | 웹 스킬과 웹 가이드에 허용할 소문자 호스트명. 생략하면 조직 단위 제한 없음. 빈 배열은 모두 차단. 하위 조직은 범위를 좁힐 수만 있음 |
| `policy.allowScreenshots` | 모델에 브라우저 스크린샷을 전달할 수 있는지 설정 |
| `policy.allowExternalLlm`, `policy.allowCustomEndpoint` | 두 값이 모두 true일 때만 사용자가 모델 서버 주소를 바꿀 수 있음. 그 외에는 지정한 게이트웨이와 모델을 사용하고 게이트웨이가 없으면 LLM을 사용하지 않음 |

`llm.baseUrl`은 인증정보, 쿼리, 프래그먼트가 없는 HTTPS 주소입니다. 상위 조직이 지정한 주소를 하위 조직에서 바꿀 수 없습니다. 상위 조직이 게이트웨이 없이 `allowExternalLlm: false`를 지정하면 LLM을 끈 것으로 보고 하위 조직에서 게이트웨이를 추가할 수 없습니다. 관리형 배포판에서는 일반판의 OpenAI 주소, 모델, 키 환경 변수로 자동 전환하지 않습니다. 게이트웨이가 사용자 인증을 요구하면 최초 사용 시 본인의 키를 설정하거나 사이트에 로그인합니다. 앱 ID, 사용자 설정, 브라우저 프로필, 자격 증명 저장소는 배포판 ID별로 분리합니다.

## 전달 전 확인

1. 설치 파일을 받은 사람은 포함된 스킬과 참고 문서를 읽을 수 있다고 가정합니다. API 키, 토큰, 비밀번호, 실데이터를 본문이나 가이드에 적지 마세요. 설치 파일, 빌드 PC의 `target`과 `dist` 폴더, 미리보기 출력도 해당 조직의 자료로 관리하세요.
2. LLM으로 요청을 해석하면 스킬 이름과 설명, 예시가 전달될 수 있고 웹 작업에서는 페이지 내용도 전송됩니다. 지정한 서버와 그 서버의 처리 범위를 확인하세요. Edwin은 주소만으로 사내 서버인지 판별하지 않습니다.
3. 사이트 제한은 Edwin의 도구 사용과 가이드 진행에 적용됩니다. 브라우저 자체의 통신, 수동 탐색, 빌드 명령의 네트워크 연결까지 통제하려면 사내 네트워크 정책을 적용하세요. 실제 시스템 접근 권한은 서버에서 확인합니다.
4. 서명과 배포 채널은 사내 절차에 맞춰 구성합니다. 일반판 GitHub 릴리스에는 조직별 설치 파일이 포함되지 않습니다. 조직별 배포판과 체험 화면은 일반판 업데이트를 조회하거나 설치하지 않습니다. 조직별 변경은 새 버전의 설치 파일로 전달하고, 운영 배포 전 깨끗한 Windows PC에서 설치, 로그인, 핵심 업무, 업그레이드와 제거를 확인하세요.
