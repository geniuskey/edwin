---
name: hacker-news
description: Hacker News 첫 페이지·Best·Ask·Show의 인기 글을 모아 한국어로 한 줄씩 요약한다. 해커 뉴스나 개발자 뉴스 인기 글을 물을 때 쓴다. 로그인이 필요 없다.
edwin:
  title: Hacker News 인기 글 요약
  kind: agent
  version: 1.0.0
  match:
    - "hacker\\s*news|해커\\s*뉴스|\\bhn\\b"
  examples:
    - Hacker News 인기 글 5개 요약해줘
    - 해커뉴스 Show HN 오늘 뭐 올라왔어?
    - HN Ask 인기 글 3개
  tools: [browser.read]
  start: https://news.ycombinator.com/
---

# Hacker News 인기 글 요약

1. 요청에 맞는 목록으로 navigate한다.
   - 기본: `https://news.ycombinator.com/` (첫 페이지)
   - 가장 좋은 글/Best: `https://news.ycombinator.com/best`
   - Ask HN: `https://news.ycombinator.com/ask`, Show HN: `https://news.ycombinator.com/show`
   - 새 글: `https://news.ycombinator.com/newest`
2. get_page_text로 목록을 읽는다. 각 글에서 순위, 제목, 사이트(괄호 속 도메인), 점수(points), 댓글 수, 토론 링크(`item?id=`)를 얻는다.
3. 개수를 말하지 않았으면 5개. 목록 순서(순위)대로 고른다.
4. 요약: 제목만으로 내용이 분명하지 않은 글은 기사 링크를 열어 첫 부분만 읽는다. 기사가 열리지 않거나 유료 장벽이면 토론 페이지(`https://news.ycombinator.com/item?id=...`)의 글과 상위 댓글로 요약한다. 글 하나에 페이지를 두 개 넘게 열지 않는다.
5. Ask HN·Show HN은 토론 페이지 본문을 읽고 요약한다.

## 결과 형식

첫 줄은 작업 요약으로 쓰이므로 "Hacker News 첫 페이지 인기 글 5개"처럼 목록과 개수를 적는다.
그다음 페이지 순위대로 글마다 한 줄: "- 제목 (사이트, N점, 댓글 M개): 요약". 제목은 영어 그대로 두고, 요약은 한국어 한 문장 100자 이내로 쓴다.
마지막 줄에 본 목록 페이지 주소만 적는다.
