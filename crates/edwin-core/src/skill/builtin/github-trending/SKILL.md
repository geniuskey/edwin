---
name: github-trending
description: GitHub Trending에서 오늘·이번 주·이번 달 인기 저장소를 언어별로 모아 소개한다. 요즘 뜨는 오픈소스, 트렌딩 저장소를 물을 때 쓴다. 로그인이 필요 없다.
edwin:
  title: GitHub 트렌딩 저장소
  kind: agent
  version: 1.0.0
  match:
    - "트렌딩|trending|인기\\s*(있는\\s*)?(저장소|레포|리포|오픈\\s*소스|프로젝트)|요즘\\s*뜨는"
  examples:
    - GitHub 트렌딩 저장소 알려줘
    - 이번 주 Rust 트렌딩 레포 5개
    - 요즘 뜨는 파이썬 오픈소스 뭐 있어?
  tools: [browser.read]
  sites: [github.com]
  start: https://github.com/trending
---

# GitHub 트렌딩 저장소

1. 요청에서 기간과 언어를 정한다.
   - 기간: 오늘 → `since=daily`, 이번 주 → `since=weekly`, 이번 달 → `since=monthly`. 말하지 않으면 `daily`.
   - 언어: 경로에 소문자로 넣는다. 예: Rust → `/trending/rust`, Python/파이썬 → `/trending/python`, C++ → `/trending/c++`, C# → `/trending/c%23`, TypeScript → `/trending/typescript`. 말하지 않으면 전체(`/trending`).
2. `https://github.com/trending/<언어>?since=<기간>`으로 navigate한다.
3. get_page_text로 목록을 읽는다. 각 항목(article)에서 `소유자 / 이름`, 설명, 언어, 전체 별 수, "N stars today/this week/this month"를 얻는다.
4. 개수를 말하지 않았으면 위에서부터 10개를 고른다. 페이지에 나온 순서가 GitHub의 순위이므로 다시 정렬하지 않는다. 저장소 페이지로 들어가지 않는다(목록에 필요한 정보가 다 있다).
5. 목록이 비어 있으면("It looks like we don’t have any trending repositories") 그렇다고 말한다.

## 결과 형식

첫 줄은 작업 요약으로 쓰이므로 "GitHub 트렌딩 · 이번 주 · Rust 상위 5개"처럼 적는다(언어가 없으면 "전체"). 그다음 페이지 순서대로 "- 소유자/이름 (언어, ★전체, +기간 증가): 설명을 한국어 한 문장으로". 마지막 줄에 본 페이지 주소.
