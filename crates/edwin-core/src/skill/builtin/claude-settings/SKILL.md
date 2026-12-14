---
name: claude-settings
description: Claude Code의 설정 파일 .claude/settings.json을 만들고 메모장으로 열어 권한(permissions)과 환경 변수(env)를 적고 확인하기까지 Windows 화면 위에서 한 단계씩 안내한다. Claude Code가 매번 허락을 묻거나 설정 파일을 어디서 어떻게 고치는지 모를 때 쓴다.
edwin:
  title: Claude Code 설정 파일(settings.json) 고치기
  kind: guide
  category: AI 코딩 도구
  version: 1.0.0
  match:
    - "settings(\\.local)?\\.json|(claude|클로드)\\s*(code|코드)?.*(설정|권한|permission)"
  examples:
    - settings.json 수정하는 법 알려줘
    - Claude Code 권한 설정 방법
    - 클로드 코드 설정 파일 어떻게 고쳐?
---

터미널에서 `.claude` 폴더와 `settings.json`을 만들고, 메모장으로 열어 권한·환경 변수 예시를 붙여 넣은 뒤 Claude Code에서 적용됐는지 확인하기까지 Windows 화면 위에서 안내합니다.
