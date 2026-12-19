//! Turning a Korean request into one of the tasks Edwin knows.
//!
//! The rule-based parser always works offline. When a Claude API key is set,
//! [`crate::claude`] interprets the request first and these rules are the
//! fallback.

use crate::period::Period;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Intent {
    /// Prepare this PC to build a repository.
    DevSetup {
        repo_hint: Option<String>,
    },
    /// Collect failed GitHub Actions runs.
    ActionsFailures {
        period: Period,
    },
    /// Do something on websites in Edwin's browser; the request is the goal.
    WebTask,
    /// Run a skill: a guided tour when `guide`, otherwise the LLM with the
    /// skill's instructions.
    Skill {
        name: String,
        title: String,
        guide: bool,
    },
    Unsupported,
}

impl Intent {
    /// The "할 일" line shown to the user.
    pub fn task(&self) -> String {
        match self {
            Self::DevSetup { repo_hint: Some(h) } => {
                format!("{h} 저장소를 이 PC에서 빌드할 수 있게 도구를 확인·설치하고 빌드합니다")
            }
            Self::DevSetup { repo_hint: None } => {
                "선택한 저장소를 이 PC에서 빌드할 수 있게 도구를 확인·설치하고 빌드합니다".into()
            }
            Self::ActionsFailures { period } => format!(
                "연결된 GitHub 계정의 저장소에서 {} 실패한 Actions 실행을 모읍니다",
                period.label()
            ),
            Self::WebTask => "Edwin 전용 브라우저에서 요청한 웹 작업을 합니다".into(),
            Self::Skill {
                title, guide: true, ..
            } => format!("Edwin 브라우저에서 ‘{title}’ 가이드를 한 단계씩 안내합니다"),
            Self::Skill { title, .. } => format!("‘{title}’ 스킬로 요청한 작업을 합니다"),
            Self::Unsupported => "지원하지 않는 요청".into(),
        }
    }
}

/// Names of the built-in tasks, as the launcher lists them next to skills.
pub const DEV_SETUP: &str = "dev-setup";
pub const ACTIONS_FAILURES: &str = "actions-failures";
pub const WEB_TASK: &str = "web-task";

/// The built-in task `name` applied to `text`, for a request the user scoped
/// to that task in the launcher.
pub fn for_task(name: &str, text: &str) -> Option<Intent> {
    match name {
        DEV_SETUP => Some(Intent::DevSetup {
            repo_hint: repo_hint(text),
        }),
        ACTIONS_FAILURES => Some(Intent::ActionsFailures {
            period: period(text),
        }),
        WEB_TASK => Some(Intent::WebTask),
        _ => None,
    }
}

#[derive(Debug, Clone)]
pub struct Interpretation {
    pub intent: Intent,
    /// "rules" or "llm".
    pub by: &'static str,
}

static ACTIONS_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(github\s*actions?|(?-u:\b)actions?(?-u:\b)|액션|워크플로|workflow|(?-u:\b)ci(?-u:\b)|파이프라인|pipeline)",
    )
    .unwrap()
});
static FAIL_WORDS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(실패|fail|깨진|깨졌|에러|오류|error|빨간|broken)").unwrap());
static SETUP_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(빌드|build|셋업|세팅|setup|set\s*up|개발\s*환경|환경\s*(구성|설정|준비)|준비|설치|컴파일|compile)")
        .unwrap()
});
/// Setup words that outweigh web words ("웹 프로젝트 빌드 환경 준비해줘").
static STRONG_SETUP_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(빌드|build|컴파일|compile|셋업|세팅|setup|set\s*up|개발\s*환경|환경\s*(구성|설정|준비))").unwrap()
});
/// Web signals no setup word outweighs: an address or a browser action.
static STRONG_WEB_WORDS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(https?://|www\.|로그인|접속|클릭|눌러)").unwrap());
/// Websites and browser work: "사이트", "로그인해서", "위키백과에서 … 요약해줘".
static WEB_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(https?://|www\.|웹|사이트|홈페이지|브라우저|browser|페이지|로그인|접속|들어가|열어서|클릭|예약|신청|주문|장바구니|메일|게시판|글\s*(올려|써)|댓글|검색|찾아서\s*(알려|정리)|폼|양식|위키|wiki|뉴스|news|블로그|유튜브|youtube|요약)",
    )
    .unwrap()
});
/// A lowercase web address ("example.com", "jenkins.corp.com"). Case matters:
/// "ASP.NET" and "VB.NET" are technologies, not sites.
static DOMAIN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?-u:\b)[a-z0-9-]+(\.[a-z0-9-]+)*\.(com|net|org|io|dev|kr|ai|app)(?-u:\b)")
        .unwrap()
});
/// Technology names that look like addresses.
const TECH_NAMES: &[&str] = &["asp.net", "vb.net", "ado.net", "socket.io", "pusher.io"];

fn has_domain(text: &str) -> bool {
    DOMAIN
        .find_iter(text)
        .any(|m| !TECH_NAMES.contains(&m.as_str()))
}

static LAST_DAYS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:최근|지난)\s*(\d{1,3})\s*일").unwrap());
static LAST_WEEKS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:최근|지난)\s*(\d{1,2})\s*주").unwrap());
/// "FolderAI를 빌드", "edwin 저장소", "folder-ai 프로젝트의".
static KOREAN_OBJECT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"([0-9A-Za-z가-힣][0-9A-Za-z가-힣._\-/]*)\s*(?:저장소|레포|리포|repo|프로젝트)?\s*(?:을|를)?\s*(?:빌드|셋업|세팅|개발|컴파일|build)",
    )
    .unwrap()
});
static LATIN_TOKEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[A-Za-z][0-9A-Za-z._\-/]*[0-9A-Za-z]|[A-Za-z]").unwrap());

/// Words that look like names but are not repositories.
const STOP_WORDS: &[&str] = &[
    "pc",
    "github",
    "git",
    "actions",
    "action",
    "ci",
    "build",
    "setup",
    "windows",
    "this",
    "my",
    "repo",
    "project",
    "please",
    "local",
    "the",
    "a",
    "dev",
    "it",
    "이",
    "내",
    "이번",
    "저장소",
    "프로젝트",
    "레포",
    "리포",
    "개발",
    "개발환경",
    "환경",
    "로컬",
    "여기",
    "현재",
    "그",
    "이것",
];

fn is_stop_word(s: &str) -> bool {
    STOP_WORDS.iter().any(|w| w.eq_ignore_ascii_case(s))
}

/// Strip Korean particles stuck to a token ("FolderAI를" -> "FolderAI").
fn strip_particles(s: &str) -> &str {
    // Not "이"/"은"/"는": names like "폴더에이아이" end in them.
    for p in ["에서는", "에서", "으로", "을", "를", "가", "의"] {
        if let Some(rest) = s.strip_suffix(p)
            && !rest.is_empty()
        {
            return rest;
        }
    }
    s
}

pub fn repo_hint(text: &str) -> Option<String> {
    // Prefer the object of "…를 빌드".
    for caps in KOREAN_OBJECT.captures_iter(text) {
        let token = strip_particles(caps.get(1)?.as_str()).trim_matches(|c| c == '.' || c == '/');
        if !token.is_empty() && !is_stop_word(token) {
            return Some(token.to_string());
        }
    }
    // Otherwise the first Latin-looking name that is not a common word.
    LATIN_TOKEN
        .find_iter(text)
        .map(|m| m.as_str())
        .find(|t| !is_stop_word(t) && t.len() > 1)
        .map(str::to_string)
}

pub fn period(text: &str) -> Period {
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    if let Some(c) = LAST_DAYS.captures(text)
        && let Ok(n) = c[1].parse::<u32>()
    {
        return Period::LastDays(n.clamp(1, 400));
    }
    if let Some(c) = LAST_WEEKS.captures(text)
        && let Ok(n) = c[1].parse::<u32>()
    {
        return Period::LastDays((n * 7).clamp(1, 400));
    }
    if compact.contains("일주일") || compact.contains("한주") {
        return Period::LastDays(7);
    }
    if compact.contains("한달") {
        return Period::LastDays(30);
    }
    if compact.contains("지난주") || compact.contains("저번주") || compact.contains("전주")
    {
        Period::LastWeek
    } else if compact.contains("이번달") || compact.contains("이달") {
        Period::ThisMonth
    } else if compact.contains("어제") {
        Period::Yesterday
    } else if compact.contains("오늘") {
        Period::Today
    } else {
        Period::ThisWeek
    }
}

/// A request the built-in rules clearly own, ahead of agent skills' match
/// rules: failed Actions, or setting up a build that is not about an error.
pub fn is_builtin_task(text: &str) -> bool {
    match interpret_with_rules(text).intent {
        Intent::ActionsFailures { .. } => true,
        Intent::DevSetup { .. } => !FAIL_WORDS.is_match(text),
        _ => false,
    }
}

pub fn interpret_with_rules(text: &str) -> Interpretation {
    let intent = if ACTIONS_WORDS.is_match(text) && FAIL_WORDS.is_match(text) {
        Intent::ActionsFailures {
            period: period(text),
        }
    } else if STRONG_WEB_WORDS.is_match(text)
        || has_domain(text)
        || (!STRONG_SETUP_WORDS.is_match(text) && WEB_WORDS.is_match(text))
    {
        Intent::WebTask
    } else if SETUP_WORDS.is_match(text) {
        Intent::DevSetup {
            repo_hint: repo_hint(text),
        }
    } else {
        Intent::Unsupported
    };
    Interpretation {
        intent,
        by: "rules",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_example_setup() {
        let i = interpret_with_rules("이 PC에서 FolderAI를 빌드할 수 있게 준비해줘.");
        assert_eq!(
            i.intent,
            Intent::DevSetup {
                repo_hint: Some("FolderAI".into())
            }
        );
    }

    #[test]
    fn spec_example_actions() {
        let i = interpret_with_rules("내 GitHub 프로젝트 중 이번 주에 실패한 Actions를 모아줘.");
        assert_eq!(
            i.intent,
            Intent::ActionsFailures {
                period: Period::ThisWeek
            }
        );
    }

    #[test]
    fn periods() {
        assert_eq!(period("지난주 실패한 CI"), Period::LastWeek);
        assert_eq!(period("최근 3일간 실패"), Period::LastDays(3));
        assert_eq!(period("오늘 깨진 워크플로"), Period::Today);
        assert_eq!(period("이번 달 실패"), Period::ThisMonth);
        assert_eq!(period("지난 2주 동안 실패한 Actions"), Period::LastDays(14));
        assert_eq!(period("최근 2주"), Period::LastDays(14));
        assert_eq!(period("최근 일주일 실패"), Period::LastDays(7));
        assert_eq!(period("지난 한 달 실패한 CI"), Period::LastDays(30));
        assert_eq!(period("최근 한달"), Period::LastDays(30));
        assert_eq!(period("지난 주 실패"), Period::LastWeek);
    }

    #[test]
    fn hints() {
        assert_eq!(
            repo_hint("folder-ai 저장소 빌드 환경 세팅해줘").as_deref(),
            Some("folder-ai")
        );
        assert_eq!(
            repo_hint("edwin 프로젝트를 빌드할 수 있게"),
            Some("edwin".into())
        );
        assert_eq!(repo_hint("개발환경 셋업해줘"), None);
        assert_eq!(repo_hint("이 저장소 빌드해줘"), None);
        assert_eq!(
            repo_hint("폴더에이아이를 빌드해줘").as_deref(),
            Some("폴더에이아이")
        );
    }

    #[test]
    fn web_tasks() {
        for t in [
            "네이버 메일에서 오늘 온 메일 제목 정리해줘",
            "example.com에 로그인해서 이번 달 청구서 찾아줘",
            "회사 게시판에 공지 글 올려줘",
            "https://news.ycombinator.com 상위 글 5개 알려줘",
            "위키백과에서 러스트 언어 역사 요약해줘",
            "Hacker News 인기 글 5개 요약해줘",
            "구글에서 검색해서 맛집 찾아줘",
            "github.io 블로그 글 목록 알려줘",
        ] {
            assert_eq!(interpret_with_rules(t).intent, Intent::WebTask, "{t}");
        }
        // Still the earlier tasks.
        assert!(matches!(
            interpret_with_rules("이 PC에서 FolderAI를 빌드할 수 있게 준비해줘.").intent,
            Intent::DevSetup { .. }
        ));
    }

    #[test]
    fn word_boundaries_and_order() {
        assert!(!matches!(
            interpret_with_rules("transaction 실패 원인 정리해줘").intent,
            Intent::ActionsFailures { .. }
        ));
        assert!(!matches!(
            interpret_with_rules("decision 오류").intent,
            Intent::ActionsFailures { .. }
        ));
        assert!(matches!(
            interpret_with_rules("어제 CI가 실패한 거 모아줘").intent,
            Intent::ActionsFailures { .. }
        ));
        assert!(matches!(
            interpret_with_rules("웹 프로젝트 빌드 환경 준비해줘").intent,
            Intent::DevSetup { .. }
        ));
        assert_eq!(
            interpret_with_rules("사이트에 로그인해서 예약 준비해줘").intent,
            Intent::WebTask
        );
    }

    #[test]
    fn strong_web_signals_beat_setup_words() {
        for t in [
            "https://jenkins.corp.com 로그인해서 빌드 눌러줘",
            "jenkins.corp.com에서 빌드 결과 확인해줘",
            "젠킨스에 접속해서 빌드 버튼 클릭해줘",
            "사내 CI 사이트 로그인해서 빌드 환경 설정 바꿔줘",
        ] {
            assert_eq!(interpret_with_rules(t).intent, Intent::WebTask, "{t}");
        }
        for t in [
            "웹 프로젝트 빌드 환경 준비해줘",
            "홈페이지 저장소 빌드할 수 있게 해줘",
            "브라우저 확장 프로젝트를 빌드해줘",
            "ASP.NET 프로젝트 빌드할 수 있게 준비해줘",
            "VB.NET 앱 컴파일 환경 준비해줘",
            "socket.io 서버 프로젝트 빌드해줘",
            "React 웹 프로젝트 셋업해줘",
            "홈페이지 프로젝트 셋업해줘",
            "블로그 저장소 개발환경 세팅해줘",
        ] {
            assert!(
                matches!(interpret_with_rules(t).intent, Intent::DevSetup { .. }),
                "{t}"
            );
        }
    }

    #[test]
    fn unsupported() {
        assert_eq!(
            interpret_with_rules("날씨 알려줘").intent,
            Intent::Unsupported
        );
    }
}
