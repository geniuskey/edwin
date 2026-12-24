# Edwin

Edwin은 Windows 어디에서든 단축키로 불러, 자연어로 웹 작업과 개인 PC 개발환경 셋업을 맡기는 데스크톱 앱입니다. Rust와 Tauri 2로 만들었습니다.

[Windows x64 설치 파일 다운로드](https://github.com/geniuskey/edwin/releases/latest/download/Edwin_x64-setup.exe) · [릴리스 기록](https://github.com/geniuskey/edwin/releases)

일반판은 시작 8초 뒤와 이후 12시간마다 새 버전을 확인합니다. 새 버전이 있으면 입력창에서 **업데이트 후 재시작** 또는 **나중에**를 선택하세요. 설치 전 파일의 서명과 버전을 확인합니다. 진행 중인 작업과 녹화를 마치고 초안을 저장한 뒤 업데이트하세요. 설정 하단에서 **업데이트 확인**을 누르거나 **새 버전 자동 확인**을 끄고 설정을 저장할 수 있습니다.

업데이트 기능이 없는 이전 빌드는 위 설치 파일로 한 번 설치하세요. 조직별 배포판과 직원 체험 화면은 공개 업데이트를 조회하지 않습니다.

## 쓰는 법

1. Edwin은 시스템 트레이에서 대기합니다. **Ctrl+Alt+Space**(설정에서 변경 가능)를 누르면 지금 쓰는 앱 위에 입력창이 열립니다.
2. 한국어로 요청하고 Enter를 누릅니다. 입력하는 동안 맞는 스킬, 저장소, 명령, 최근 요청이 한 목록에 나오고, 오른쪽에 고른 항목의 설명과 쓸 수 있는 키가 보입니다(아래 ‘입력창’).
3. 할 일과 실행 대상이 표시됩니다. 저장소가 여러 개 맞으면 고르라고 묻고, 하나도 맞지 않으면 폴더를 직접 고를 수 있습니다.
4. 조회와 진단은 바로 실행합니다. 도구 설치와 빌드는 대상과 명령을 보여 주고, 승인한 항목만 실행합니다. 웹 작업은 기본으로 조회만 합니다. 설정에서 변경을 허용하면 보내기·게시·제출·구매처럼 결과가 남는 동작을 실행 직전에 확인받고 합니다.
5. Esc를 누르거나 창을 닫아도 작업은 계속됩니다. 다시 열면 진행 상황을 보고 취소할 수 있습니다. 창이 닫혀 있을 때 작업이 선택·승인을 기다리거나 끝나면 알림을 띄웁니다.
6. 끝나면 확인한 결과와 적용된 변경을 보여 줍니다. 실패하거나 취소하면 완료된 단계, 실패하거나 중단된 단계, 이미 적용된 변경을 보여 줍니다.

### 입력창

Edwin이 할 수 있는 일을 처음부터 늘어놓지 않습니다. 빈 입력창에는 최근 요청과 추천 스킬 몇 개만 보이고, 나머지는 입력해서 찾습니다. 창 높이는 보여 줄 내용에 맞춰 바뀝니다.

- **찾기**: 스킬은 제목, 이름, 카테고리, 설명, 예시 문장, 사이트로 찾습니다. 초성(`ㅈㅈㅅ` → 저장소)과 여러 단어(`github 저장소`)도 되고, 한글을 조합하는 중에도 결과가 유지됩니다. 자주 쓴 스킬과 저장소가 위로 올라옵니다.
- **범위**: `/`는 스킬만(비워 두면 카테고리별 전체 목록), `@`는 저장소만, `>`는 명령만(설정 열기, 가이드 녹화기, Edwin 브라우저 열기, 스킬 폴더 열기, 끝난 작업 지우기, 종료) 봅니다.
- **스킬 지정**: 스킬이나 기본 기능(셋업·Actions 조회·웹 작업)을 고르고 Enter(또는 Tab)를 누르면 입력창에 그 이름이 붙고, 이어서 적은 요청은 해석을 거치지 않고 바로 그것으로 실행합니다. Backspace나 Esc로 풉니다. 가이드는 고르면 바로 시작합니다.
- **규칙에 맞는 요청**: 입력한 문장이 어떤 스킬의 `match` 규칙에 맞으면 ‘이 스킬이 실행합니다’로 맨 위에 보여 주고, Enter를 누르면 그 스킬로 실행합니다. 맞는 스킬이 없으면 ‘Edwin에게 맡기기’가 요청을 해석해 고릅니다.
- **키**: ↑↓ 이동, Enter 실행, Tab 입력창에 채우기(최근 요청, 예시), 빈 입력창에서 ↑ 이전 요청. 저장소는 Enter 편집기, Ctrl+Enter 터미널, Shift+Enter 탐색기, Ctrl+G 웹, Ctrl+Shift+C 경로 복사, Ctrl+B 빌드 준비. 마우스는 한 번 눌러 고르고 한 번 더 눌러 실행합니다.

### 할 수 있는 일

**로컬 개발환경 셋업**: `이 PC에서 FolderAI를 빌드할 수 있게 준비해줘.`

- 저장소 파일에서 요구 사항을 읽습니다: `package.json`(engines, packageManager, 잠금 파일), `.nvmrc`, `.node-version`, `Cargo.toml`(rust-version), `rust-toolchain(.toml)`, `go.mod`, `pyproject.toml`(requires-python), `requirements.txt`, `.python-version`, `*.csproj`/`*.sln`/`global.json`, `pom.xml`, `build.gradle(.kts)`, `CMakeLists.txt`. Tauri 프로젝트의 `src-tauri`도 함께 봅니다.
- 설치된 도구의 버전을 확인합니다(Git, Node.js, pnpm, Yarn, Bun, Rust, Visual Studio C++ 빌드 도구, Python, Go, .NET SDK, JDK, Maven, Gradle, CMake).
- 부족한 도구를 승인받은 뒤 `winget`으로 설치합니다(pnpm·Yarn은 `npm install -g`). 설치 후에는 PATH를 레지스트리에서 다시 읽고 버전을 다시 확인해, 실제로 요구를 만족했는지로 성공을 판단합니다.
- 설치된 버전이 요구보다 높으면(예: Node 22에 `^18` 요구) 자동으로 내리지 않고 버전 관리자를 안내합니다.
- 실제 빌드 명령을 실행하고 출력을 보여 줍니다. 실패하면 실패한 명령, 오류 부분, 전체 로그 파일을 보여 줍니다.

**GitHub Actions 실패 내역 조회**: `내 GitHub 프로젝트 중 이번 주에 실패한 Actions를 모아줘.`

- 연결된 계정으로 접근할 수 있는 저장소(소유, 협업, 조직)에서 실패한 실행을 모읍니다. 보관된 저장소는 건너뜁니다.
- 저장소, 워크플로 이름, 실행 번호, 실행 시각, 브랜치와 이벤트, 상세 링크를 보여 줍니다.
- 기간: 오늘, 어제, 이번 주(월요일부터), 지난주, 이번 달, 최근 N일. 말하지 않으면 이번 주입니다.
- 결과가 없거나 계정 연결이 필요하면 그렇다고 표시하고, 그 자리에서 토큰을 넣어 이어서 실행할 수 있습니다.

**웹 작업(브라우저 자동화)**: `위키백과에서 러스트 언어 역사 요약해줘.`, `사내 포털에서 이번 주 회의실 예약 현황 알려줘.`

- 설정한 LLM이 Edwin 전용 프로필로 띄운 Microsoft Edge(없으면 Chrome)를 조작합니다. 이동, 페이지 읽기, 찾기, 클릭, 입력, 키, 양식, 스크롤, 탭, 스크린샷을 함수 도구(function calling)로 제공하고, Edwin이 DevTools 프로토콜로 각 동작을 실행합니다. 이미지 입력을 지원하지 않는 모델이면 스크린샷 없이 페이지 구조와 글만으로 작업합니다.
- 평소 쓰는 브라우저와 프로필이 분리되어 있습니다. 로그인이 필요하면 Edwin이 브라우저 창을 앞으로 가져오고, 사용자가 직접 로그인한 뒤 ‘로그인했어요’를 누르면 이어서 진행합니다. 설정의 ‘Edwin 브라우저 열기’로 미리 로그인해 둘 수도 있으며, 로그인 상태는 프로필에 남습니다.
- 기본은 조회 전용입니다. 페이지 읽기, 이동, 스크롤, 검색과 링크, 탭, ‘더 보기’처럼 보기만 하는 것으로 확인된 클릭만 실행하고, 나머지 클릭과 여러 줄 입력, 제출은 묻지 않고 막습니다. 스크립트로 움직이는 메뉴도 막힐 수 있습니다. 주소를 여는 것만으로 처리되는 사이트(예: `/logout`)로 이동하는 것까지 막지는 못합니다.
- 설정의 ‘웹 작업에서 변경 허용’을 켜면 결과가 남는 동작(보내기·게시·제출·구매·삭제 같은 버튼 클릭, 메시지 입력란이나 POST 양식에서 Enter)은 실행 전에 사이트와 동작을 보여 주고 확인을 받습니다. ‘이 사이트는 이번 작업 동안 다시 묻지 않기’를 고를 수 있습니다. 실행한 동작은 ‘적용된 변경’에 남습니다.
- 비밀번호 입력란에는 입력하지 않습니다. http·https가 아닌 주소(`file:`, `javascript:` 등)로는 이동하지 않습니다. 페이지 안의 글은 지시가 아니라 데이터로 다루도록 모델에 지시합니다.
- 모델이 사용자만 정할 수 있는 것을 물으면 그 자리에서 답할 수 있습니다. 끝나면 결과 요약, 방문한 사이트, 요청 횟수와 토큰 사용량을 보여 줍니다.
- 웹 작업은 한 번에 하나씩 실행합니다. 다른 웹 작업이 있으면 끝날 때까지 기다립니다.

**단계별 가이드(튜토리얼)**: `GitHub에 저장소 만드는 법 알려줘`, `GitHub Pages 설정하는 방법`, 또는 입력창에서 가이드를 찾아 선택

- 게임 튜토리얼처럼 실제 사이트 위에서 한 단계씩 안내합니다. Edwin 브라우저를 열고, 눌러야 할 곳을 노란 테두리로 강조하고, 말풍선으로 설명합니다. 사용자가 직접 해 보면 조건(주소 이동, 입력, 스위치 켜기, 문구 표시)을 확인해 다음 단계로 넘어가고, 설명만 있는 단계는 ‘다음’을 누릅니다. 말풍선은 머리글을 끌어 옮길 수 있습니다(두 번 누르면 제자리). 이전·건너뛰기·접기·끝내기를 할 수 있고, 다른 페이지에 있으면 ‘그 페이지로 이동’을 제안합니다.
- Edwin은 클릭이나 입력을 대신하지 않습니다. 진행 상황은 입력창의 작업 단계 목록에도 표시됩니다.
- **[GitHub에 새 저장소 만들고 Pages로 배포하기](crates/edwin-core/src/skill/builtin/github-new-repo-pages/guide.json)**는 입력창에 `GitHub에 새 저장소 만들고 Pages로 배포하는 법 알려줘`를 입력하면 시작합니다. 브라우저에서 공개 저장소를 만들고 예제 `index.html`을 커밋한 뒤, Settings → Pages에서 해당 브랜치의 `/ (root)`를 배포합니다. 마지막에 Visit site로 인사말을 확인하고 사이트 주소를 복사합니다.
- 다른 기본 가이드로는 첫 웹페이지 만들어 보기(로그인 불필요), GitHub 저장소 만들기, GitHub Pages로 웹사이트 게시하기(기존 저장소), GitHub Actions 첫 워크플로 만들기, 터미널 열고 opencode 시작하기, Claude Code 설정 파일(settings.json) 고치기(Windows 화면 가이드)가 있습니다.
- **Windows 화면 가이드**(`"surface": "desktop"`): 브라우저 대신 Windows 화면 위에 같은 방식으로 안내합니다. 작업 표시줄의 시작 단추, 터미널 창 같은 대상을 UI Automation으로 찾아 노란 테두리로 강조하고, 말풍선은 포커스를 빼앗지 않고 대상 옆에 뜹니다. 단계 완료는 앞에 있는 창, 실행 중인 프로세스, 새 터미널에서 찾을 수 있는 명령(레지스트리의 PATH), 저장된 환경 변수, 파일로 확인합니다. ‘열어 주기’ 버튼은 정해진 프로그램(터미널, 환경 변수 창, 디스크 관리, 장치 관리자, 서비스, 작업 관리자, 탐색기, 제어판, `ms-settings:` 설정 페이지)만 엽니다. 시작 메뉴·검색 창이나 UAC 확인 창 위에는 그릴 수 없어 말풍선을 옆에 두고, 관리자 권한 창은 안쪽 컨트롤 대신 창 전체를 가리킵니다.
- 가이드는 `kind: guide` 스킬입니다(아래 ‘스킬’). 단계는 스킬 폴더의 `guide.json`에 적습니다(`crates/edwin-core/src/skill/builtin/*/guide.json` 참고). 예전 방식대로 설정 폴더의 `guides` 폴더에 넣은 `*.json`(`id`, `title`, `summary`, `match` 포함)도 계속 읽습니다.
  - `guide.json`: `start`(첫 페이지), `capture`(페이지에서 읽어 `{이름}`으로 쓸 값: `selector`+`attr`, 또는 URL 정규식의 이름 있는 그룹), `steps`.
  - 단계: `title`, `body`(`**굵게**`, `` `코드` ``, `- ` 목록), `tip`, `code`(복사 버튼), `page`(진행할 URL 정규식), `goto`(이동할 주소), `target`(강조할 요소: `selector`와 `text`, 배열이면 차례로 시도), `done`·`skip`(조건: `url`, `exists`, `filled`, `checked`, `present`, `text`, `any`, `not`).
  - 데스크톱 가이드(`"surface": "desktop"`, `start`·`capture`·`page`·`goto` 없음): `target`은 `window`(`process`, `class`, `title` 정규식)와 그 안의 컨트롤(`automationId`, `controlType`, `name` 정규식), `open`(열어 줄 프로그램 이름), 조건은 `active`(앞에 있는 창), `window`(보이는 창), `element`, `process`, `onPath`, `env`(`name`, `contains`), `file`, `any`, `not`.

**웹 가이드 녹화하기**

1. 입력창에 `>녹화`를 입력하고 Enter를 누릅니다. 시작 주소에서 계정 정보와 `?`, `#` 이후 부분을 빼고 ‘녹화 시작’을 누릅니다.
2. Edwin 새 탭에 ‘녹화 중’이 뜨면 버튼과 링크를 누르고 입력란이나 선택 항목을 사용해 보세요. 동작이 최대 60단계로 기록됩니다. 로그인할 때는 ‘일시 정지’를 누르세요. 시범 중 직접 누른 게시·전송 버튼은 실제 사이트에 적용됩니다.
3. ‘녹화 끝내기’를 누릅니다. 도구가 보이지 않으면 전역 단축키로 Edwin을 열어서 끝낼 수 있습니다. 가이드에 이름을 붙이고 단계별 제목과 설명을 수정하세요. 순서를 바꾸거나 설명 단계를 추가할 수도 있습니다.
4. 각 단계 아래에 표시된 CSS 선택자와 경로를 눌러 확인합니다. 인접한 두 단계의 경로가 다르면 다음 경로에 도착할 때 자동 진행합니다. 경로를 비우면 수동으로 진행하고 선택자를 비우면 강조 표시를 생략합니다.
5. ‘내 가이드에 저장’을 누르면 바로 실행하거나 입력창에서 이름으로 찾을 수 있습니다. ‘공유할 폴더 열기’로 찾은 `recorded-…` 폴더를 이름 그대로 다른 사람의 개인 스킬 폴더에 복사하면 같은 가이드를 사용할 수 있습니다.

녹화 범위는 시작 주소와 프로토콜·호스트·포트가 같은 페이지의 본문입니다. 다른 탭, iframe 안쪽, Windows 앱은 녹화하지 않습니다. 입력란의 값과 키 입력은 기록하지 않습니다. 버튼 문구, 요소 식별자, URL 경로에 개인 정보가 포함될 수 있으니 저장과 공유 전에 확인하세요. 초안은 앱을 종료하면 사라집니다.

**스킬**: 사내 포털 조회 같은 작업을 코드 없이 추가합니다.

- 스킬은 `SKILL.md`(Agent Skills 형식 + `edwin:` 블록)가 든 폴더입니다. 개인 스킬 폴더(입력창에서 `>스킬 폴더 열기`)나 설정의 ‘팀 스킬 폴더’(공유 폴더, 동기화한 저장소)에 넣으면 검색 목록에 추가되고, 같은 이름이면 내장 < 팀 < 개인 순으로 대신합니다.
- 기본 스킬(로그인 필요 없음, 바이브 코딩을 배우는 비개발자용):
  - **첫 웹페이지 만들어 보기**(가이드, LLM 불필요): `첫 웹페이지 만드는 법 알려줘`, `코딩 처음인데 어떻게 시작해?`. W3Schools Tryit 편집기에서 제목을 바꾸고, 문장을 더하고, 색을 입혀 보며 HTML이 화면이 되는 과정을 익힙니다.
  - **오류 메시지 쉽게 풀이**: `이 에러 무슨 뜻이야? npm ERR! code ENOENT`. 뜻, 원인, 해 볼 일, AI에게 할 말, 다음에 혼자 알아볼 단서를 쉬운 한국어로 알려 줍니다. 처음 보는 오류면 검색해서 확인합니다.
  - **개발 용어 쉽게 풀이**: `API가 뭐야?`, `터미널이랑 명령 프롬프트 차이가 뭐예요?`. MDN이나 위키백과에서 확인하고, 비유와 AI에게 일을 시키는 예시 문장으로 설명합니다.
- 입력창에서 직접 지정하거나, `match` 규칙이 맞거나, LLM이 고르면 그 스킬의 지시대로 웹 작업을 합니다. `category`를 적으면 `/` 목록에서 그 이름으로 묶입니다. 기본은 읽기 전용이라 결과가 남는 동작을 하지 않고(`tools: [browser]` 스킬도 설정에서 변경을 허용해야 합니다), `sites`에 적은 사이트로만 이동합니다. 승인 게이트와 비밀번호 차단 같은 Edwin의 규칙은 스킬이 바꿀 수 없습니다.
- 작성 규칙: [docs/skills.md](docs/skills.md).

### 계정과 키

- **GitHub**: 이 순서로 찾습니다. ① 설정에서 넣은 토큰(Windows 자격 증명 관리자에 보관) ② 환경 변수 `GITHUB_TOKEN`/`GH_TOKEN` ③ GitHub CLI 로그인(`gh auth login`). 클래식 토큰은 `repo` 권한, 세분화된 토큰은 Actions·Metadata 읽기 권한이 필요합니다. GitHub Enterprise Server는 설정에서 API 주소를 `https://호스트/api/v3`로 바꿉니다.
- **LLM API**: OpenAI 호환 Chat Completions API를 씁니다(OpenAI, Azure OpenAI, 사내 LLM 게이트웨이, vLLM, Ollama, LM Studio 등). 설정에서 API 주소, 모델(서버의 `/models` 목록에서 고르거나 직접 입력), API 키(Windows 자격 증명 관리자에 보관), 키를 보낼 헤더(`Authorization`이면 `Bearer 키`, `api-key` 같은 다른 이름이면 키 그대로), 추가 헤더(한 줄에 `이름: 값`, 값에 `${환경변수}` 사용 가능)를 정하고 ‘연결 테스트’로 확인합니다. 설정이 비어 있으면 `OPENAI_BASE_URL`, `EDWIN_LLM_MODEL`, `OPENAI_API_KEY` 환경 변수를 씁니다.
  - 요청 해석: JSON 스키마 응답(`response_format`)으로 해석하고, 서버가 지원하지 않으면 일반 응답에서 JSON을 읽습니다. LLM이 없거나 실패하면 내장 규칙으로 해석하므로 개발환경 셋업과 Actions 조회는 LLM 없이도 동작합니다.
  - 웹 작업: 도구 호출을 지원하는 모델이 필요합니다. 설정이 없으면 작업 화면에서 바로 입력할 수 있습니다. 긴 작업에서 대화가 커지지 않도록 최근 스크린샷 2장만 남기고, 오래된 긴 도구 결과는 줄여서 보냅니다.

## 조직별 설치 파일

Windows에서 `pnpm builder`를 실행하면 **Edwin Builder**가 열립니다. 조직을 고르고 **직원 화면으로 실행**을 누르면 설치 없이 현재 편집한 스킬과 정책을 체험할 수 있습니다. 입력창에 `/`를 입력해 스킬을 확인하세요. 체험용 설정과 계정은 분리되지만 PC와 웹에서 수행한 작업은 실제로 적용됩니다.

체험을 마치면 **체험 종료**를 누릅니다. 구성이 마음에 들면 **설정 저장** 후 **설치 파일 만들기**를 누릅니다. 제작 도구는 직원용 설치 파일에 포함되지 않습니다.

[Edwin Edition 제작 가이드](docs/editions.md)에서 상위 조직의 스킬 상속, 기능과 사내 LLM 제한, 별도 사내 폴더 사용법을 설명합니다. Windows 빌드 환경에서 아래 명령으로 예제를 만들 수 있습니다.

```powershell
pnpm edition preview platform
pnpm edition build platform
pnpm edition verify platform  # 선택 사항. 7-Zip 필요
```

사용자에게는 `dist/Edwin-platform-1.0.0-Setup.exe` 하나를 전달합니다. [플랫폼개발팀](editions/platform/edition.yaml)과 [품질검증팀](editions/qa/edition.yaml)은 같은 [전사 공통 구성](editions/company/edition.yaml)을 상속합니다.

## 일반판 릴리스

`package.json`, `Cargo.toml`의 워크스페이스 버전, `src-tauri/tauri.conf.json`의 버전을 함께 올립니다. `cargo check --workspace`로 `Cargo.lock`을 갱신하고 `node scripts/release.mjs version`으로 일치 여부를 확인합니다. 버전은 `0.1.0` 형식으로 지정합니다.

`main`에 푸시하면 [Windows 워크플로](.github/workflows/windows.yml)가 새 버전인지 검사합니다. 기존 최신 태그보다 높은 버전이면 테스트와 빌드 성공 후 해당 커밋에 태그를 만들고 일반판 설치 파일, 서명 파일과 `latest.json`을 함께 게시합니다. 태그는 미리 만들지 마세요. Actions에서 수동 실행하면 릴리스 없이 테스트용 설치 파일만 보관합니다.

서명에 쓰는 `TAURI_SIGNING_PRIVATE_KEY`와 `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`는 GitHub Actions의 저장소 비밀값으로 관리합니다. 개인 키와 암호는 별도로 안전하게 백업하세요. 기존 앱이 새 버전을 검증하려면 같은 키가 필요합니다. 이 서명은 Windows Authenticode 코드 서명과 별개입니다.

## 빌드

Windows에서:

```powershell
winget install Rustlang.Rustup
winget install Microsoft.VisualStudio.2022.BuildTools --override "--wait --passive --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
winget install OpenJS.NodeJS.LTS
npm install -g pnpm

pnpm install
pnpm dev        # 개발 실행
pnpm build      # 설치 파일(NSIS, MSI) 만들기: target/release/bundle/
```

프런트엔드는 번들러 없는 HTML/CSS/JS(`ui/`)라 Node.js는 Tauri CLI에만 필요합니다. `cargo run -p edwin`으로도 실행됩니다. 직접 실행하면 입력창이 바로 열리고, Windows 시작 시(`--autostart`)에는 트레이에만 머뭅니다.

## 구조

```
crates/edwin-core/   작업 엔진 (Tauri와 무관, 단독 테스트 가능)
  intent.rs          요청 해석 (내장 규칙)
  llm.rs             OpenAI 호환 API 호출, 헤더, 요청 해석
  repos.rs           로컬 Git 저장소 찾기와 순위
  launcher.rs        입력창의 저장소 검색과 열기, 스킬과 함께 쓰는 사용 기록
  requirements.rs    저장소 파일에서 필요한 도구·버전·빌드 명령 읽기
  tools.rs           도구 버전 확인, winget/brew 설치 계획
  version.rs         npm·PEP 440·고정 버전 등 버전 조건 해석
  shell.rs           취소 가능한 명령 실행, 로그, PATH 다시 읽기
  github.rs          GitHub REST (계정, 저장소, 실패한 실행)
  jobs.rs            백그라운드 작업, 선택·승인 대기, 취소, 결과 요약
  setup_job.rs       개발환경 셋업 작업
  actions_job.rs     Actions 실패 조회 작업
  browser/           브라우저 실행기: DevTools 프로토콜 클라이언트, 도구 세트 동작,
                     페이지 읽기(page.js), 키 입력, 함수 도구 정의(tools.rs),
                     확인이 필요한 동작 판별
  browser_job.rs     웹 작업 (LLM 에이전트 루프, 확인 게이트, 스킬 규칙)
  skill/             스킬: SKILL.md 읽기·검증, 폴더 우선순위, 규칙 선택, 내장 스킬(builtin/),
                     입력창 검색(search.rs: 점수, 초성, 사용 빈도)
  guide/             단계별 가이드: 형식과 페이지 오버레이(overlay.js),
                     Windows 화면 확인(desktop.rs: 창, UI Automation, PATH, 환경 변수)
  guide_job.rs       가이드 진행 (단계 확인, 이동, 완료 판정)
  desktop_guide_job.rs  Windows 화면 가이드 진행 (앱이 그리는 오버레이에 상태 전달)
src-tauri/           트레이, 전역 단축키, 입력창, 알림, 명령, 화면 가이드 오버레이(overlay.rs)
ui/                  입력창 화면 (검색 목록과 상세, 작업, 설정), 화면 가이드 말풍선(guide.*)
```

작업은 백엔드가 소유하고, 화면은 `job-updated` 이벤트로 받은 상태를 그리기만 합니다. 그래서 창을 닫아도 작업이 이어지고, 다시 열면 같은 상태를 보여 줍니다.

## 테스트

```sh
cargo test --workspace
# 실제 요청을 터미널에서 실행 (선택·승인은 표준 입력으로 응답)
cargo run -p edwin-core --example cli -- "이번 주에 실패한 Actions를 모아줘"
# LLM을 쓰는 요청 (예: 로컬 Ollama)
OPENAI_BASE_URL=http://localhost:11434/v1 EDWIN_LLM_MODEL=<모델> \
  cargo run -p edwin-core --example cli -- "Hacker News 인기 글 5개 요약해줘"
# 브라우저 실행기만 시험: 한 줄에 하나씩 {"name": "navigate", "input": {"url": "example.com"}}
cargo run -p edwin-core --example browser_probe -- calls.jsonl
```

---

© 2026 [Euiyun Lab](https://euiyun.com)
