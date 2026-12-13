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
    pub(crate) fn validate(&self) -> Result<(), String> {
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
}

/// "어떻게", "방법", "가이드": the user wants to learn, not to have it done.
static GUIDANCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(가이드|튜토리얼|tutorial|guide|안내|알려|가르쳐|배우|배워|익히|어떻게|방법|는\s*법|하는\s*거|how\s+to|따라\s*하)")
        .unwrap()
});

/// The request asks to be taught rather than to have it done.
pub fn asks_for_guidance(text: &str) -> bool {
    GUIDANCE.is_match(text)
}
