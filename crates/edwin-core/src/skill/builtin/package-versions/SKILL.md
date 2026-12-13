---
name: package-versions
description: npm, PyPI, crates.io에서 패키지의 최신 버전, 릴리스 날짜, 라이선스를 조회한다. 라이브러리나 패키지의 최신 버전을 물을 때 쓴다. 로그인이 필요 없다.
edwin:
  title: 패키지 최신 버전 조회
  kind: agent
  version: 1.0.0
  match:
    - "npm|pypi|pip|crates?(\\.io)?|cargo|크레이트|패키지|라이브러리"
    - "최신|버전|릴리스|릴리즈|release|version"
  examples:
    - npm에서 react 최신 버전 알려줘
    - pypi requests 패키지 최신 버전이랑 릴리스 날짜
    - crates.io에서 serde랑 tokio 최신 버전 비교해줘
  tools: [browser.read]
  sites: [registry.npmjs.org, pypi.org, crates.io]
---

# 패키지 최신 버전 조회

레지스트리의 공개 JSON API를 우선 읽는다. 웹 페이지보다 빠르고 정확하다.

1. 요청에서 패키지 이름과 레지스트리를 정한다.
   - 레지스트리를 말하지 않았으면 이름과 맥락으로 고른다: JavaScript/Node → npm, Python/pip → PyPI, Rust/cargo → crates.io.
   - 그래도 알 수 없으면 ask_user로 묻는다.
2. 패키지마다 아래 주소로 navigate한 뒤 get_page_text로 JSON을 읽는다.
   - npm: `https://registry.npmjs.org/<이름>/latest` → `version`, `license`, `description`.
     릴리스 날짜는 `https://registry.npmjs.org/-/v1/search?text=<이름>&size=5`에서 `package.name`이 정확히 같은 항목의 `package.date`.
     www.npmjs.com 웹 페이지는 봇 확인에 막히므로 열지 않는다.
   - PyPI: `https://pypi.org/pypi/<이름>/json` → `info.version`, `info.license`(비었으면 `info.license_expression`), `info.requires_python`, `info.summary`.
     JSON이 길면 find로 `upload_time`을 찾는다(릴리스 날짜).
   - crates.io: `https://crates.io/api/v1/crates/<이름>` → `crate.max_stable_version`(없으면 `crate.max_version`), `crate.updated_at`, `crate.description`, `versions[0].license`, `versions[0].rust_version`.
3. 404나 "Not Found"이면 그 패키지는 없다고 적고, 비슷한 이름을 추측해 다시 찾지 않는다.

## 결과 형식

패키지마다 한 줄씩, "- 이름(레지스트리): 버전, 릴리스 날짜(YYYY-MM-DD), 라이선스, 한 줄 설명". 최소 지원 런타임(requires_python, rust_version, engines)이 있으면 덧붙인다. 여러 개를 비교해 달라고 했으면 마지막에 한 줄로 비교한다.
