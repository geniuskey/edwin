//! Guided tours: step-by-step tutorials shown on top of real web pages, like
//! a game tutorial. Edwin opens its browser, highlights the element to use,
//! explains it in a bubble and moves on when the user has done the step.
//!
//! Guides are data (JSON): a guide skill carries one in its `guide.json`
//! (see [`crate::skill`]). A guide with `"surface": "desktop"` runs on the
//! Windows desktop instead: it points at windows and controls found with UI
//! Automation and checks windows, processes, PATH and environment variables.

pub mod desktop;

use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

/// Where a guide happens.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Surface {
    /// Web pages in Edwin's browser.
    #[default]
    Web,
    /// Windows itself: the taskbar, Start, apps.
    Desktop,
}

/// A top-level window on the desktop: every part given must match.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WindowSel {
    /// Program name, ".exe" optional, case ignored: "WindowsTerminal".
    pub process: Option<String>,
    /// Window class, exactly: "Shell_TrayWnd".
    pub class: Option<String>,
    /// Regular expression (case ignored) tested against the title.
    pub title: Option<String>,
}

/// On a page: the first visible match of `selector` whose text, label or
/// value contains `text` (case ignored). Either may be left out.
///
/// On the desktop: `window`, or a control in it found with UI Automation by
/// `automationId`, `controlType` ("button", "edit", "listitem", ...) and
/// `name` (regular expression, case ignored).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Target {
    pub selector: Option<String>,
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<WindowSel>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub automation_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub control_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl Target {
    fn is_web(&self) -> bool {
        self.selector.is_some() || self.text.is_some()
    }

    fn is_desktop(&self) -> bool {
        self.window.is_some()
            || self.automation_id.is_some()
            || self.control_type.is_some()
            || self.name.is_some()
    }

    fn validate_desktop(&self) -> Result<(), String> {
        if self.is_web() {
            return Err("데스크톱 가이드의 대상에는 selector와 text를 쓸 수 없습니다".into());
        }
        let w = self
            .window
            .as_ref()
            .ok_or("데스크톱 대상에는 window가 필요합니다")?;
        w.validate()?;
        if let Some(t) = &self.control_type
            && desktop::control_type_id(t).is_none()
        {
            return Err(format!("알 수 없는 controlType: {t}"));
        }
        if let Some(n) = &self.name {
            rust_regex(n, "name")?;
        }
        Ok(())
    }
}

impl WindowSel {
    fn validate(&self) -> Result<(), String> {
        if *self == WindowSel::default() {
            return Err("window에는 process, class, title 중 하나가 필요합니다".into());
        }
        if let Some(t) = &self.title {
            rust_regex(t, "title")?;
        }
        Ok(())
    }
}

/// A variable saved for the user or the machine (not this process's copy).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EnvCheck {
    pub name: String,
    /// Holds only when the value contains this (case ignored).
    pub contains: Option<String>,
}

impl Targets {
    pub fn list(&self) -> &[Target] {
        match self {
            Targets::One(t) => std::slice::from_ref(t),
            Targets::Any(v) => v,
        }
    }
}

/// One target or several alternatives tried in order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Targets {
    One(Target),
    Any(Vec<Target>),
}

/// Holds when every part that is given holds. Web parts are evaluated in
/// the page, desktop parts by Edwin.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Condition {
    /// Desktop: the window in front matches.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active: Option<WindowSel>,
    /// Desktop: a shown window matches.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<WindowSel>,
    /// Desktop: a control is shown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub element: Option<Targets>,
    /// Desktop: a program with this name runs ("opencode" or "opencode.exe").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub process: Option<String>,
    /// Desktop: a new terminal would find this command on PATH.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_path: Option<String>,
    /// Desktop: a saved environment variable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub env: Option<EnvCheck>,
    /// Desktop: a file or folder exists; `%VAR%` is expanded.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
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
    /// Desktop: a program Edwin opens when asked (see [`desktop::LAUNCHERS`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub open: Option<String>,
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
    pub surface: Surface,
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
        if self.surface == Surface::Desktop {
            return self.validate_desktop().map(|()| vec![]);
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
            let desktop = s.open.is_some()
                || s.target
                    .iter()
                    .flat_map(|t| t.list())
                    .any(Target::is_desktop)
                || [&s.done, &s.skip]
                    .into_iter()
                    .flatten()
                    .any(Condition::has_desktop);
            if desktop {
                return Err(at(
                    "open, window, automationId 같은 항목은 \"surface\": \"desktop\" 가이드에서만 씁니다".into(),
                ));
            }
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

impl Guide {
    fn validate_desktop(&self) -> Result<(), String> {
        if !self.start.is_empty() || !self.capture.is_empty() {
            return Err("데스크톱 가이드에는 start와 capture를 쓸 수 없습니다".into());
        }
        for (i, s) in self.steps.iter().enumerate() {
            let at = |e: String| format!("{}번째 단계: {e}", i + 1);
            if s.page.is_some() || s.goto.is_some() {
                return Err(at("데스크톱 가이드에는 page와 goto를 쓸 수 없습니다".into()));
            }
            if let Some(o) = &s.open
                && desktop::launcher(o).is_none()
            {
                return Err(at(format!("알 수 없는 open: {o}")));
            }
            for t in s.target.iter().flat_map(|t| t.list()) {
                t.validate_desktop().map_err(at)?;
            }
            for c in [&s.done, &s.skip].into_iter().flatten() {
                c.validate_desktop().map_err(at)?;
            }
        }
        Ok(())
    }
}

impl Condition {
    fn has_desktop(&self) -> bool {
        self.active.is_some()
            || self.window.is_some()
            || self.element.is_some()
            || self.process.is_some()
            || self.on_path.is_some()
            || self.env.is_some()
            || self.file.is_some()
            || self.any.iter().any(Condition::has_desktop)
            || self.not.as_deref().is_some_and(Condition::has_desktop)
    }

    fn has_web(&self) -> bool {
        self.url.is_some()
            || self.exists.is_some()
            || self.filled.is_some()
            || self.checked.is_some()
            || self.present.is_some()
            || self.text.is_some()
            || self.any.iter().any(Condition::has_web)
            || self.not.as_deref().is_some_and(Condition::has_web)
    }

    fn validate_desktop(&self) -> Result<(), String> {
        if *self == Condition::default() {
            return Err("빈 조건이 있습니다".into());
        }
        if self.has_web() {
            return Err(
                "데스크톱 가이드의 조건에는 url, exists, filled, checked, present, text를 쓸 수 없습니다"
                    .into(),
            );
        }
        for w in [&self.active, &self.window].into_iter().flatten() {
            w.validate()?;
        }
        for t in self.element.iter().flat_map(|t| t.list()) {
            t.validate_desktop()?;
        }
        for p in [&self.process, &self.on_path].into_iter().flatten() {
            if p.trim().is_empty() || p.contains(['/', '\\']) {
                return Err(format!("프로그램 이름이 아닙니다: {p}"));
            }
        }
        if let Some(e) = &self.env
            && e.name.trim().is_empty()
        {
            return Err("env에는 name이 필요합니다".into());
        }
        if let Some(f) = &self.file {
            validate_local_file(f)?;
        }
        for c in &self.any {
            c.validate_desktop()?;
        }
        if let Some(c) = &self.not {
            c.validate_desktop()?;
        }
        Ok(())
    }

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

/// A regular expression Edwin evaluates itself (desktop guides).
const FILE_VARS: [&str; 9] = [
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "PROGRAMDATA",
    "PROGRAMFILES",
    "PROGRAMFILES(X86)",
    "SYSTEMROOT",
    "WINDIR",
    "TEMP",
];

/// A `file` condition is probed every tick, so a shared guide must not point
/// it at a network share or fold other environment variables into the path.
fn validate_local_file(f: &str) -> Result<(), String> {
    let parts: Vec<&str> = f.split('%').collect();
    if parts.len().is_multiple_of(2) {
        return Err(format!("file의 %가 짝이 맞지 않습니다: {f}"));
    }
    for var in parts.iter().skip(1).step_by(2) {
        if !FILE_VARS.contains(&var.to_ascii_uppercase().as_str()) {
            return Err(format!(
                "file에 쓸 수 없는 변수입니다: %{var}% (가능: {})",
                FILE_VARS.join(", ")
            ));
        }
    }
    let b = f.as_bytes();
    let drive =
        b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/');
    if !drive && !(f.starts_with('%') && parts.len() > 1) {
        return Err(format!(
            "file은 C:\\ 같은 드라이브 경로나 %USERPROFILE% 같은 폴더 변수로 시작해야 합니다: {f}"
        ));
    }
    Ok(())
}

fn rust_regex(re: &str, what: &str) -> Result<(), String> {
    Regex::new(re)
        .map(|_| ())
        .map_err(|e| format!("{what} 정규식 오류: {re} ({e})"))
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

    #[test]
    fn desktop_guides_keep_to_desktop_parts() {
        let desktop = |step: &str| {
            guide(&format!(
                r#"{{"surface":"desktop","id":"g","title":"t","steps":[{step}]}}"#
            ))
        };
        desktop(
            r#"{"title":"a","open":"terminal","target":{"window":{"class":"Shell_TrayWnd"},"automationId":"StartButton","controlType":"button","name":"^(시작|Start)$"},
                "done":{"any":[{"active":{"process":"WindowsTerminal"}},{"onPath":"node"},{"env":{"name":"JAVA_HOME"}},
                    {"file":"%UserProfile%\\.claude\\settings.json"},{"file":"C:/tools/x"}]}}"#,
        )
        .unwrap();
        for bad in [
            r#"{"title":"a","open":"cmd.exe"}"#,
            r#"{"title":"a","page":"x"}"#,
            r#"{"title":"a","done":{"url":"x"}}"#,
            r#"{"title":"a","target":{"automationId":"StartButton"}}"#,
            r#"{"title":"a","target":{"window":{}}}"#,
            r#"{"title":"a","target":{"window":{"class":"x"},"controlType":"spinner"}}"#,
            r#"{"title":"a","done":{"active":{"title":"("}}}"#,
            r#"{"title":"a","done":{"process":"C:/x/a.exe"}}"#,
            r#"{"title":"a","done":{"not":{}}}"#,
            r#"{"title":"a","done":{"file":"\\\\host\\share\\x"}}"#,
            r#"{"title":"a","done":{"file":"//host/share/x"}}"#,
            r#"{"title":"a","done":{"file":"%USERPROFILE%\\%GITHUB_TOKEN%"}}"#,
            r#"{"title":"a","done":{"file":"%HOMESHARE%\\x"}}"#,
            r#"{"title":"a","done":{"file":"%USERPROFILE\\x"}}"#,
            r#"{"title":"a","skip":{"any":[{"file":"x\\y"}]}}"#,
        ] {
            assert!(desktop(bad).is_err(), "{bad}");
        }
        assert!(
            guide(r#"{"surface":"desktop","id":"g","title":"t","start":"https://x.example/","steps":[{"title":"a"}]}"#)
                .is_err()
        );
        // Desktop parts in a web guide.
        assert!(
            guide(r#"{"id":"g","title":"t","start":"https://x.example/","steps":[{"title":"a","done":{"onPath":"node"}}]}"#)
                .is_err()
        );
    }
}
