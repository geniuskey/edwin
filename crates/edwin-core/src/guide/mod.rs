//! Guided tours: step-by-step tutorials shown on top of real web pages, like
//! a game tutorial. Edwin opens its browser, highlights the element to use,
//! explains it in a bubble and moves on when the user has done the step.
//!
//! Guides are data (JSON): the built-in ones for github.com live next to this
//! file, and more can be dropped into the guides folder (`*.json`), e.g. for
//! in-house sites.

use regex::Regex;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::LazyLock;

const BUILT_IN: &[&str] = &[
    include_str!("github-new-repo.json"),
    include_str!("github-pages.json"),
    include_str!("github-actions.json"),
];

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

/// A guide as listed in the launcher.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GuideInfo {
    pub id: String,
    pub title: String,
    pub summary: String,
    pub site: String,
    pub steps: usize,
    pub built_in: bool,
}

impl Guide {
    pub fn info(&self, built_in: bool) -> GuideInfo {
        GuideInfo {
            id: self.id.clone(),
            title: self.title.clone(),
            summary: self.summary.clone(),
            site: self.site.clone(),
            steps: self.steps.len(),
            built_in,
        }
    }

    fn validate(&self) -> Result<(), String> {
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
        Ok(())
    }

    fn matches(&self, text: &str) -> bool {
        !self.keywords.is_empty()
            && self
                .keywords
                .iter()
                .all(|k| Regex::new(&format!("(?i){k}")).is_ok_and(|r| r.is_match(text)))
    }
}

/// The built-in guides, then those in `dir` (a later guide with the same id
/// replaces an earlier one). Files that cannot be read are reported in the
/// second list.
pub fn catalog(dir: Option<&Path>) -> (Vec<(Guide, bool)>, Vec<String>) {
    let mut guides: Vec<(Guide, bool)> = BUILT_IN
        .iter()
        .map(|s| (serde_json::from_str(s).expect("built-in guide"), true))
        .collect();
    let mut errors = vec![];
    let mut files: Vec<_> = dir
        .and_then(|d| std::fs::read_dir(d).ok())
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("json"))
        })
        .collect();
    files.sort();
    for path in files {
        let parsed = std::fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|s| serde_json::from_str::<Guide>(&s).map_err(|e| e.to_string()))
            .and_then(|g| g.validate().map(|_| g));
        match parsed {
            Ok(g) => {
                guides.retain(|(x, _)| x.id != g.id);
                guides.push((g, false));
            }
            Err(e) => errors.push(format!("{}: {e}", path.display())),
        }
    }
    (guides, errors)
}

/// "어떻게", "방법", "가이드": the user wants to learn, not to have it done.
static GUIDANCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(가이드|튜토리얼|tutorial|guide|안내|알려|가르쳐|배우|배워|익히|어떻게|방법|는\s*법|하는\s*거|how\s+to|따라\s*하)")
        .unwrap()
});

/// The guide a request asks for, by the rules.
pub fn find_for_request<'a>(text: &str, guides: &'a [(Guide, bool)]) -> Option<&'a Guide> {
    if !GUIDANCE.is_match(text) {
        return None;
    }
    guides.iter().map(|(g, _)| g).find(|g| g.matches(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_guides_are_valid() {
        let (guides, errors) = catalog(None);
        assert!(errors.is_empty());
        assert_eq!(guides.len(), BUILT_IN.len());
        for (g, _) in &guides {
            g.validate().unwrap();
            for k in &g.keywords {
                Regex::new(k).unwrap();
            }
            for s in &g.steps {
                assert!(!s.title.is_empty() && !s.body.is_empty(), "{}", g.id);
            }
        }
    }

    #[test]
    fn picks_guides_from_requests() {
        let (guides, _) = catalog(None);
        let pick = |t: &str| find_for_request(t, &guides).map(|g| g.id.as_str());
        assert_eq!(
            pick("GitHub에 저장소 만드는 법 알려줘"),
            Some("github-new-repo")
        );
        assert_eq!(pick("깃허브 레포 생성 가이드"), Some("github-new-repo"));
        assert_eq!(pick("GitHub Pages 설정하는 방법"), Some("github-pages"));
        assert_eq!(
            pick("깃허브 페이지로 웹사이트 올리는 법"),
            Some("github-pages")
        );
        assert_eq!(
            pick("GitHub Actions 워크플로 처음 만드는 방법 알려줘"),
            Some("github-actions")
        );
        // Not asking for guidance, or no guide for it.
        assert_eq!(pick("GitHub에 저장소 만들어줘"), None);
        assert_eq!(pick("날씨 알려줘"), None);
    }

    #[test]
    fn folder_guides_replace_built_ins() {
        let dir = std::env::temp_dir().join(format!("edwin-guides-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("a.json"),
            r#"{"id":"github-pages","title":"사내판","start":"https://intra.example/x","steps":[{"title":"t","body":"b"}]}"#,
        )
        .unwrap();
        std::fs::write(dir.join("bad.json"), "{").unwrap();
        let (guides, errors) = catalog(Some(&dir));
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(errors.len(), 1);
        let g = guides.iter().find(|(g, _)| g.id == "github-pages").unwrap();
        assert_eq!(g.0.title, "사내판");
        assert!(!g.1);
    }
}
