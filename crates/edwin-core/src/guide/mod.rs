//! Guided tours: step-by-step tutorials shown on top of real web pages, like
//! a game tutorial. Edwin opens its browser, highlights the element to use,
//! explains it in a bubble and moves on when the user has done the step.
//!
//! Guides are data (JSON): a guide skill carries one in its `guide.json`
//! (see [`crate::skill`]).

use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

/// An element on the page: the first visible match of `selector` whose text,
/// label or value contains `text` (case ignored). Either may be left out.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Target {
    pub selector: Option<String>,
    pub text: Option<String>,
}

/// One target or several alternatives tried in order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Targets {
    One(Target),
    Any(Vec<Target>),
}

/// Holds when every part that is given holds. Evaluated in the page.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Condition {
    /// JavaScript regular expression tested against the page URL.
    pub url: Option<String>,
    /// A matching element is on the page and visible.
    pub exists: Option<Targets>,
    /// A matching input has a non-empty value.
    pub filled: Option<Targets>,
    /// A matching checkbox, radio or switch is on.
    pub checked: Option<Targets>,
    /// An element matching this CSS selector is in the document, shown or not.
    pub present: Option<String>,
    /// The page's visible text contains this.
    pub text: Option<String>,
    /// At least one of these holds.
    pub any: Vec<Condition>,
    /// This does not hold.
    pub not: Option<Box<Condition>>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GuideStep {
    pub title: String,
    /// Light markup: **bold**, `code`, line breaks, "- " lists. `{var}` is
    /// replaced with captured values.
    pub body: String,
    pub tip: Option<String>,
    /// Text to copy (a workflow file, a command), shown with a copy button.
    pub code: Option<String>,
    /// Where the step happens (regular expression for the URL). Elsewhere the
    /// bubble says so and offers `goto`.
    pub page: Option<String>,
    /// Page to open when the user asks Edwin to take them there.
    pub goto: Option<String>,
    /// Element to highlight.
    pub target: Option<Targets>,
    /// The step is done when this holds; without it the user presses Next.
    pub done: Option<Condition>,
    /// Skip the step when this already holds as it starts.
    pub skip: Option<Condition>,
}

/// A value read from the page on every check, for `{name}` in later steps.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Capture {
    /// Read `attr` (or the value / text) of the first match of `selector`.
    pub name: Option<String>,
    pub selector: Option<String>,
    pub attr: Option<String>,
    /// Or: a regular expression on the URL whose named groups become values.
    pub url: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Guide {
    pub id: String,
    pub title: String,
    pub summary: String,
    /// Shown in the list: "github.com".
    pub site: String,
    /// Regular expressions (case ignored) that must all match a request for
    /// it to pick this guide, together with a word asking for guidance.
    #[serde(rename = "match")]
    pub keywords: Vec<String>,
    /// First page to open.
    pub start: String,
    pub capture: Vec<Capture>,
    pub steps: Vec<GuideStep>,
}

impl Guide {
    /// Err when the guide cannot be used; otherwise warnings about parts
    /// only the browser can check.
    pub(crate) fn validate(&self) -> Result<Vec<String>, String> {
        if self.id.trim().is_empty() || self.title.trim().is_empty() {
            return Err("id와 title이 필요합니다".into());
        }
        if self.steps.is_empty() {
            return Err("steps가 비어 있습니다".into());
        }
        let start = reqwest::Url::parse(&self.start).map_err(|_| "start가 URL이 아닙니다")?;
        if !matches!(start.scheme(), "http" | "https") {
            return Err("start는 http 또는 https 주소여야 합니다".into());
        }
        let mut warnings = vec![];
        for c in &self.capture {
            if let Some(u) = &c.url {
                check_regex(u, "capture.url", &mut warnings)?;
            }
        }
        for (i, s) in self.steps.iter().enumerate() {
            let at = |e: String| format!("{}번째 단계: {e}", i + 1);
            let mut w = vec![];
            if let Some(p) = &s.page {
                check_regex(p, "page", &mut w).map_err(at)?;
            }
            for c in [&s.done, &s.skip].into_iter().flatten() {
                c.validate(&mut w).map_err(at)?;
            }
            warnings.extend(w.into_iter().map(at));
        }
        Ok(warnings)
    }
}

impl Condition {
    fn validate(&self, warnings: &mut Vec<String>) -> Result<(), String> {
        if *self == Condition::default() {
            return Err("빈 조건이 있습니다".into());
        }
        if let Some(u) = &self.url {
            check_regex(u, "url", warnings)?;
        }
        for c in &self.any {
            c.validate(warnings)?;
        }
        if let Some(c) = &self.not {
            c.validate(warnings)?;
        }
        Ok(())
    }
}

/// JavaScript-only syntax: backreferences and `[^]` (any character).
static JS_ONLY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\\[1-9]|\\k<[A-Za-z_][A-Za-z0-9_]*>|\[\^\]").unwrap());

/// Check a JavaScript regular expression with Rust's syntax. Look-around,
/// which Rust lacks, is checked as a plain group; with backreferences or
/// `[^]` the rest is checked and a warning added, since only the browser
/// can tell.
fn check_regex(re: &str, what: &str, warnings: &mut Vec<String>) -> Result<(), String> {
    let plain = ["(?<=", "(?<!", "(?=", "(?!"]
        .iter()
        .fold(re.to_string(), |s, look| s.replace(look, "(?:"));
    let Err(e) = Regex::new(&plain) else {
        return Ok(());
    };
    let rest = JS_ONLY.replace_all(&plain, "(?:)");
    if rest != plain && Regex::new(&rest).is_ok() {
        warnings.push(format!(
            "{what} 정규식 {re}은(는) 브라우저에서만 확인할 수 있습니다 ({e})"
        ));
        return Ok(());
    }
    Err(format!("{what} 정규식 오류: {re} ({e})"))
}

/// "어떻게", "방법", "가이드", "하는 법": the user wants to learn, not to have it done.
static GUIDANCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(가이드|튜토리얼|tutorial|\bguide|가르쳐|배우|배워|익히|어떻게|방법|는\s*법|법\s*(을\s*)?알려|how\s+to|따라\s*하|(처음|입문|기초)[^.?!]*(알려|싶|시작))")
        .unwrap()
});

/// Gentler ways to ask ("…하는 거 알려줘", "안내해줘"): guidance only about GitHub.
static WEAK_GUIDANCE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"는\s*(거|것)\s*(좀\s*)?알려|안내\s*해").unwrap());

static GITHUB: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)github|깃허브|깃헙|(^|[^a-z])(git|repos?|repository|pages|actions?|workflows?)([^a-z]|$)|저장소|리포지토리|레포([^트]|$)|워크\s*플로").unwrap()
});

/// Words of a task to be done for the user ("실패한 … 알려줘", "요약해줘").
static TASK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(실패|모아|요약|조회|찾아|검색해|정리해|빌드해|빌드할\s*수|분석해)").unwrap()
});

/// Lists to be shown ("목록 알려줘"), unless the user asks how to see them
/// ("내역 보는 법").
static LISTING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"목록|내역|현황").unwrap());
static HOW_TO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"는\s*법|방법").unwrap());

/// The request asks to be taught rather than to have it done.
pub fn asks_for_guidance(text: &str) -> bool {
    let asks = GUIDANCE.is_match(text) || (WEAK_GUIDANCE.is_match(text) && GITHUB.is_match(text));
    asks && !TASK.is_match(text) && (!LISTING.is_match(text) || HOW_TO.is_match(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guidance_words() {
        for t in [
            "GitHub에 저장소 만드는 법 알려줘",
            "Pages 설정법 알려줘",
            "Actions 어떻게 써?",
            "깃허브 레포 생성 가이드",
            "how to create a repo",
            "Actions 실행 내역 보는 법 알려줘",
            "깃허브에 저장소 만드는 거 알려줘",
            "GitHub Pages 설정 안내해줘",
        ] {
            assert!(asks_for_guidance(t), "{t}");
        }
        for t in [
            "이번 주 실패한 Actions 알려줘",
            "이 웹사이트 요약해서 알려줘",
            "저장소 목록 알려줘",
            "날씨 알려줘",
            "FolderAI를 빌드할 수 있게 방법을 찾아줘",
            "회의실 예약하는 거 알려줘",
            "오늘 일정 안내해줘",
            "회의실 예약 현황 알려줘",
        ] {
            assert!(!asks_for_guidance(t), "{t}");
        }
    }

    fn guide(json: &str) -> Result<Vec<String>, String> {
        serde_json::from_str::<Guide>(json).unwrap().validate()
    }

    #[test]
    fn validates_regexes_and_conditions() {
        let base = |step: &str| {
            format!(r#"{{"id":"g","title":"t","start":"https://x.example/","steps":[{step}]}}"#)
        };
        guide(&base(
            r#"{"title":"a","page":"^https://x\\.example/(?!new)(?<o>[^/]+)","done":{"any":[{"url":"/a"},{"text":"b"}]}}"#,
        ))
        .unwrap();
        let w = guide(&base(
            r#"{"title":"a","page":"/(a|b)/\\1$","done":{"url":"x[^]y"}}"#,
        ))
        .unwrap();
        assert_eq!(w.len(), 2, "{w:?}");
        assert!(w[0].starts_with("1번째 단계: page"));
        assert!(guide(&base(r#"{"title":"a","page":"(unclosed\\1"}"#)).is_err());
        assert!(guide(&base(r#"{"title":"a","page":"(unclosed"}"#)).is_err());
        assert!(guide(&base(r#"{"title":"a","done":{}}"#)).is_err());
        assert!(guide(&base(r#"{"title":"a","skip":{"not":{}}}"#)).is_err());
        assert!(guide(&base(r#"{"title":"a","done":{"any":[{}]}}"#)).is_err());
        assert!(guide(&base(r#"{"title":"a","done":{"url":"["}}"#)).is_err());
    }
}
