//! Skills: folders with a `SKILL.md` (Agent Skills format plus an `edwin:`
//! block) that tell Edwin what to do for a kind of request. Built-in skills
//! are compiled in; team and personal folders add or replace them by name.
//! The rules are in `docs/skills.md`.

pub mod recording;
pub mod search;

use crate::guide::{self, Guide};
use regex::Regex;
use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

const MAX_SKILL_MD: u64 = 64 * 1024;
const MAX_FILE: u64 = 256 * 1024;
const MAX_FILES: usize = 50;
const MAX_DESCRIPTION: usize = 1024;
const MAX_CATEGORY: usize = 40;

/// Tool groups a skill may ask for.
pub const BROWSER: &str = "browser";
pub const BROWSER_READ: &str = "browser.read";

macro_rules! built_in {
    (guide $name:literal) => {
        (
            $name,
            include_str!(concat!("builtin/", $name, "/SKILL.md")),
            Some(include_str!(concat!("builtin/", $name, "/guide.json"))),
        )
    };
    (agent $name:literal) => {
        (
            $name,
            include_str!(concat!("builtin/", $name, "/SKILL.md")),
            None,
        )
    };
}

/// Built-in skills: name, SKILL.md and, for guides, guide.json.
const BUILT_IN: &[(&str, &str, Option<&str>)] = &[
    built_in!(guide "github-new-repo"),
    built_in!(guide "github-pages"),
    built_in!(guide "github-actions"),
    built_in!(guide "first-web-page"),
    // Rules are tried in reverse, so the combined guide wins over either part.
    built_in!(guide "github-new-repo-pages"),
    built_in!(guide "opencode-start"),
    built_in!(guide "claude-settings"),
    built_in!(agent "tech-terms"),
    // After tech-terms: "이 에러 무슨 뜻이야" is about the error.
    built_in!(agent "error-explainer"),
];

static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new("^[a-z0-9][a-z0-9-]{0,63}$").unwrap());
pub fn valid_host(host: &str) -> bool {
    !host.starts_with("*.") && SITE.is_match(host)
}

static SITE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(\*\.)?[a-z0-9]([a-z0-9-]*[a-z0-9])?(\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)*$").unwrap()
});

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// The LLM does the work with the skill's tools.
    #[default]
    Agent,
    /// A step-by-step guide from `guide.json`; no LLM.
    Guide,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Confirm {
    #[default]
    Default,
    /// Confirm every click, key press and input, without "don't ask again".
    Strict,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Source {
    BuiltIn,
    Team,
    User,
}

/// The `edwin:` block of the frontmatter.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Meta {
    pub title: Option<String>,
    pub kind: Kind,
    /// Group the launcher lists the skill under.
    pub category: Option<String>,
    pub version: Option<String>,
    pub owner: Option<String>,
    #[serde(rename = "match")]
    pub keywords: Vec<String>,
    pub examples: Vec<String>,
    pub tools: Option<Vec<String>>,
    pub sites: Vec<String>,
    pub start: Option<String>,
    pub confirm: Confirm,
}

/// SKILL.md frontmatter. Other Agent Skills fields are accepted and ignored.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Front {
    name: String,
    description: String,
    #[serde(default)]
    edwin: Meta,
    #[serde(default, rename = "license")]
    _license: Option<IgnoredAny>,
    #[serde(default, rename = "compatibility")]
    _compatibility: Option<IgnoredAny>,
    #[serde(default, rename = "metadata")]
    _metadata: Option<IgnoredAny>,
    #[serde(default, rename = "allowed-tools")]
    _allowed_tools: Option<IgnoredAny>,
}

#[derive(Debug, Clone)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub meta: Meta,
    /// Instructions for the model (Markdown).
    pub body: String,
    pub source: Source,
    /// The skill's folder; `None` for built-ins.
    pub dir: Option<PathBuf>,
    /// Files under `references/`, relative to `dir`, with `/` separators.
    pub references: Vec<String>,
    pub(crate) packaged: std::sync::Arc<std::collections::BTreeMap<String, String>>,
    /// For `kind: guide`.
    pub guide: Option<Guide>,
    /// `meta.keywords`, compiled.
    matchers: Vec<Regex>,
    /// Problems that do not stop the skill from loading.
    pub warnings: Vec<String>,
}

impl Skill {
    pub fn title(&self) -> &str {
        self.meta.title.as_deref().unwrap_or(&self.name)
    }

    pub fn is_guide(&self) -> bool {
        self.meta.kind == Kind::Guide
    }

    /// Only the default tool group, or `browser.read` without `browser`:
    /// consequential actions are refused instead of confirmed.
    pub fn read_only(&self) -> bool {
        match &self.meta.tools {
            None => true,
            Some(t) => !t.iter().any(|x| x == BROWSER),
        }
    }

    pub fn strict(&self) -> bool {
        self.meta.confirm == Confirm::Strict
    }

    /// The model may open `host`: `sites` is empty or lists it.
    pub fn site_allowed(&self, host: &str) -> bool {
        let host = host.to_ascii_lowercase();
        self.meta.sites.is_empty()
            || self.meta.sites.iter().any(|s| match s.strip_prefix("*.") {
                Some(base) => host.ends_with(&format!(".{base}")),
                None => host == *s,
            })
    }

    /// The site the skill works on, for display: the guide's, the start
    /// page's, or the first allowed one.
    pub fn site(&self) -> String {
        let start = self
            .meta
            .start
            .as_deref()
            .or(self.guide.as_ref().map(|g| g.start.as_str()));
        self.guide
            .as_ref()
            .map(|g| g.site.clone())
            .filter(|s| !s.is_empty())
            .or_else(|| start.and_then(host_of))
            .or_else(|| self.meta.sites.first().cloned())
            .unwrap_or_default()
    }

    /// Every `match` expression matches `text`.
    fn matches(&self, text: &str) -> bool {
        !self.matchers.is_empty() && self.matchers.iter().all(|r| r.is_match(text))
    }

    /// The rules pick this skill for `text`.
    fn picks(&self, text: &str) -> bool {
        self.matches(text) && (!self.is_guide() || guide::asks_for_guidance(text))
    }

    /// Read one of the skill's reference files.
    pub fn read_reference(&self, path: &str) -> Result<String, String> {
        let path = path.trim().trim_start_matches("./").replace('\\', "/");
        if let Some(text) = self.packaged.get(&path) {
            return Ok(text.clone());
        }
        let dir = self
            .dir
            .as_ref()
            .ok_or("이 스킬에는 참고 파일이 없습니다")?;
        if !self.references.contains(&path) {
            return Err(format!(
                "There is no reference file {path}. Files: {}",
                self.references.join(", ")
            ));
        }
        read_limited(&dir.join(&path), MAX_FILE)
    }

    fn validate(&mut self, folder: Option<&str>) -> Result<(), String> {
        if !NAME.is_match(&self.name) {
            return Err("name은 소문자·숫자·하이픈 64자 이하여야 합니다".into());
        }
        if let Some(f) = folder
            && f != self.name
        {
            return Err(format!("name({})이 폴더 이름({f})과 다릅니다", self.name));
        }
        let description = self.description.trim();
        if description.is_empty() {
            return Err("description이 필요합니다".into());
        }
        if description.chars().count() > MAX_DESCRIPTION {
            return Err(format!("description은 {MAX_DESCRIPTION}자 이하여야 합니다"));
        }
        if let Some(c) = &mut self.meta.category {
            *c = c.trim().to_string();
            if c.is_empty() || c.chars().count() > MAX_CATEGORY {
                return Err(format!("category는 1~{MAX_CATEGORY}자여야 합니다"));
            }
        }
        if let Some(v) = &self.meta.version {
            semver::Version::parse(v).map_err(|_| format!("version({v})이 semver가 아닙니다"))?;
        }
        self.matchers = compile_keywords(&self.meta.keywords)?;
        if let Some(tools) = &self.meta.tools {
            if let Some(t) = tools.iter().find(|t| *t != BROWSER && *t != BROWSER_READ) {
                return Err(format!("알 수 없는 tools 항목: {t}"));
            }
            if tools.is_empty() && !self.is_guide() {
                return Err("tools가 비어 있습니다".into());
            }
        }
        for s in &mut self.meta.sites {
            *s = s.trim().to_ascii_lowercase();
            if !SITE.is_match(s) {
                return Err(format!("sites 항목이 호스트 이름이 아닙니다: {s}"));
            }
        }
        if let Some(start) = &self.meta.start {
            let host = host_of(start).ok_or("start는 http 또는 https 주소여야 합니다")?;
            if !self.site_allowed(&host) {
                return Err(format!("start의 호스트({host})가 sites에 없습니다"));
            }
        }
        if self.is_guide() {
            let mut g = self
                .guide
                .take()
                .ok_or("kind: guide에는 guide.json이 필요합니다")?;
            g.id = self.name.clone();
            g.title = self.title().to_string();
            if g.summary.is_empty() {
                g.summary = description.to_string();
            }
            if let Some(s) = &self.meta.start {
                g.start = s.clone();
            }
            if g.site.is_empty() {
                g.site = match g.surface {
                    guide::Surface::Web => host_of(&g.start).unwrap_or_default(),
                    guide::Surface::Desktop => "Windows".into(),
                };
            }
            let warnings = g.validate().map_err(|e| format!("guide.json: {e}"))?;
            self.warnings
                .extend(warnings.into_iter().map(|w| format!("guide.json: {w}")));
            self.guide = Some(g);
        } else {
            self.guide = None;
        }
        if !self.meta.keywords.is_empty() {
            if let Some(e) = self.meta.examples.iter().find(|e| !self.matches(e)) {
                return Err(format!("examples의 ‘{e}’가 match 규칙에 맞지 않습니다"));
            }
            if let Some(e) = self.meta.examples.iter().find(|e| !self.picks(e)) {
                self.warnings.push(format!(
                    "examples의 ‘{e}’는 배우려는 요청으로 보이지 않아 규칙으로는 이 가이드가 골라지지 않습니다 \
                     (‘방법’, ‘하는 법’, ‘가이드’처럼 묻거나 LLM이 고르게 하세요)"
                ));
            }
        }
        Ok(())
    }
}

/// `match` expressions, case ignored. One that matches anything is refused.
fn compile_keywords(keywords: &[String]) -> Result<Vec<Regex>, String> {
    keywords
        .iter()
        .map(|k| {
            let r = Regex::new(&format!("(?i){k}"))
                .map_err(|e| format!("match 정규식 오류: {k} ({e})"))?;
            if r.is_match("") {
                return Err(format!("match 정규식이 빈 문자열에도 맞습니다: {k}"));
            }
            Ok(r)
        })
        .collect()
}

/// Read a text file of at most `limit` bytes; symbolic links are refused.
fn read_limited(path: &Path, limit: u64) -> Result<String, String> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let meta = std::fs::symlink_metadata(path).map_err(|e| format!("{name}: {e}"))?;
    if meta.file_type().is_symlink() {
        return Err(format!("{name}이 심볼릭 링크입니다"));
    }
    let mut text = String::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(limit + 1).read_to_string(&mut text))
        .map_err(|e| format!("{name}: {e}"))?;
    if let Some(t) = text.strip_prefix('\u{feff}') {
        text = t.to_string();
    }
    if text.len() as u64 > limit {
        return Err(format!("{name}이 {}KiB보다 큽니다", limit / 1024));
    }
    Ok(text)
}

pub(crate) fn host_of(url: &str) -> Option<String> {
    reqwest::Url::parse(url)
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https"))
        .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
}

/// Split `---` frontmatter from the body.
fn split_front(text: &str) -> Result<(&str, &str), String> {
    let t = text.strip_prefix('\u{feff}').unwrap_or(text);
    let rest = t
        .strip_prefix("---")
        .and_then(|r| r.strip_prefix("\r\n").or_else(|| r.strip_prefix('\n')))
        .ok_or("SKILL.md는 --- 로 시작하는 frontmatter가 필요합니다")?;
    let mut pos = 0;
    for line in rest.split_inclusive('\n') {
        if line.trim_end() == "---" {
            return Ok((&rest[..pos], &rest[pos + line.len()..]));
        }
        pos += line.len();
    }
    Err("frontmatter를 닫는 --- 가 없습니다".into())
}

/// Parse a SKILL.md; the error carries the owner when it could be read.
pub(crate) fn parse(
    text: &str,
    guide_json: Option<&str>,
    source: Source,
    dir: Option<PathBuf>,
    references: Vec<String>,
    folder: Option<&str>,
) -> Result<Skill, (String, Option<String>)> {
    let (front, body) = split_front(text).map_err(|e| (e, None))?;
    let front: Front =
        serde_yaml_ng::from_str(front).map_err(|e| (format!("frontmatter: {e}"), None))?;
    let owner = front.edwin.owner.clone();
    let guide = match (front.edwin.kind, guide_json) {
        (Kind::Guide, Some(j)) => Some(
            serde_json::from_str::<Guide>(j)
                .map_err(|e| (format!("guide.json: {e}"), owner.clone()))?,
        ),
        _ => None,
    };
    let mut skill = Skill {
        name: front.name.trim().to_string(),
        description: front.description.trim().to_string(),
        meta: front.edwin,
        body: body.trim().to_string(),
        source,
        dir,
        references,
        guide,
        packaged: Default::default(),
        matchers: vec![],
        warnings: vec![],
    };
    skill.validate(folder).map_err(|e| (e, owner))?;
    Ok(skill)
}

/// Files of a skill folder, relative, with `/` separators.
fn list_files(dir: &Path) -> Result<Vec<String>, String> {
    let mut out = vec![];
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).map_err(|e| e.to_string())? {
            let e = e.map_err(|e| e.to_string())?;
            let ty = e.file_type().map_err(|e| e.to_string())?;
            if ty.is_dir() {
                stack.push(e.path());
            } else if ty.is_file() {
                let rel = e
                    .path()
                    .strip_prefix(dir)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                let limit = if rel == "SKILL.md" {
                    MAX_SKILL_MD
                } else {
                    MAX_FILE
                };
                if e.metadata().map_err(|e| e.to_string())?.len() > limit {
                    return Err(format!("{rel}이 {}KiB보다 큽니다", limit / 1024));
                }
                out.push(rel);
                if out.len() > MAX_FILES {
                    return Err(format!("파일이 {MAX_FILES}개보다 많습니다"));
                }
            }
        }
    }
    out.sort();
    Ok(out)
}

pub fn load_folder(dir: &Path, source: Source) -> Result<Skill, (String, Option<String>)> {
    let files = list_files(dir).map_err(|e| (e, None))?;
    let text = read_limited(&dir.join("SKILL.md"), MAX_SKILL_MD).map_err(|e| (e, None))?;
    let guide_json = files
        .iter()
        .any(|f| f == "guide.json")
        .then(|| read_limited(&dir.join("guide.json"), MAX_FILE))
        .transpose()
        .map_err(|e| (e, None))?;
    let references = files
        .into_iter()
        .filter(|f| f.starts_with("references/"))
        .collect();
    let folder = dir.file_name().map(|f| f.to_string_lossy().to_string());
    parse(
        &text,
        guide_json.as_deref(),
        source,
        Some(dir.to_path_buf()),
        references,
        folder.as_deref(),
    )
}

/// A guide file from the old guides folder, as a guide skill.
fn from_legacy_guide(path: &Path) -> Result<Skill, String> {
    let text = read_limited(path, MAX_FILE)?;
    let mut g: Guide = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let warnings = g.validate()?;
    let matchers = compile_keywords(&g.keywords)?;
    if g.site.is_empty() {
        g.site = host_of(&g.start).unwrap_or_default();
    }
    Ok(Skill {
        name: g.id.clone(),
        description: g.summary.clone(),
        meta: Meta {
            title: Some(g.title.clone()),
            kind: Kind::Guide,
            keywords: g.keywords.clone(),
            ..Meta::default()
        },
        body: String::new(),
        source: Source::User,
        dir: None,
        references: vec![],
        guide: Some(g),
        packaged: Default::default(),
        matchers,
        warnings,
    })
}

/// Where skills come from; later places replace earlier ones by name.
#[derive(Debug, Default)]
pub struct Dirs<'a> {
    pub team: &'a [PathBuf],
    /// `*.json` guides from before skills.
    pub legacy_guides: Option<&'a Path>,
    pub user: Option<&'a Path>,
    pub disabled: &'a [String],
}

fn sorted_entries(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    v.sort();
    v
}

/// Add `s`, replacing a skill of the same name; replacing a built-in one and
/// the skill's warnings are reported in `errors` so they are not missed.
fn add(skills: &mut Vec<Skill>, errors: &mut Vec<String>, s: Skill, from: &str) {
    errors.extend(s.warnings.iter().map(|w| format!("{from}: {w}")));
    if s.source != Source::BuiltIn
        && skills
            .iter()
            .any(|x| x.name == s.name && x.source == Source::BuiltIn)
    {
        let from = s
            .dir
            .as_ref()
            .map(|d| d.display().to_string())
            .unwrap_or_else(|| s.name.clone());
        errors.push(format!("{from}: 내장 스킬 {}을(를) 대체합니다", s.name));
    }
    skills.retain(|x| x.name != s.name);
    skills.push(s);
}

fn load_dir(skills: &mut Vec<Skill>, errors: &mut Vec<String>, dir: &Path, source: Source) {
    for path in sorted_entries(dir) {
        if std::fs::symlink_metadata(path.join("SKILL.md")).is_err() {
            continue;
        }
        match load_folder(&path, source) {
            Ok(s) => add(skills, errors, s, &path.display().to_string()),
            Err((e, Some(o))) => errors.push(format!("{}: {e} (문의: {o})", path.display())),
            Err((e, None)) => errors.push(format!("{}: {e}", path.display())),
        }
    }
}

/// Built-in skills, then team folders, old guides and the personal folder.
/// Skills that cannot be loaded are reported in the second list.
pub fn catalog(dirs: &Dirs) -> (Vec<Skill>, Vec<String>) {
    catalog_from(dirs, true)
}

pub(crate) fn catalog_from(dirs: &Dirs, builtins: bool) -> (Vec<Skill>, Vec<String>) {
    let mut skills = vec![];
    let mut errors = vec![];
    for (name, md, guide_json) in BUILT_IN.iter().filter(|_| builtins) {
        let s = parse(md, *guide_json, Source::BuiltIn, None, vec![], Some(name))
            .expect("built-in skill");
        add(&mut skills, &mut errors, s, name);
    }
    for dir in dirs.team {
        load_dir(&mut skills, &mut errors, dir, Source::Team);
    }
    if let Some(dir) = dirs.legacy_guides {
        for path in sorted_entries(dir) {
            if !path
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("json"))
            {
                continue;
            }
            match from_legacy_guide(&path) {
                Ok(s) => add(&mut skills, &mut errors, s, &path.display().to_string()),
                Err(e) => errors.push(format!("{}: {e}", path.display())),
            }
        }
    }
    if let Some(dir) = dirs.user {
        load_dir(&mut skills, &mut errors, dir, Source::User);
    }
    skills.retain(|s| !dirs.disabled.contains(&s.name));
    (skills, errors)
}

#[cfg(test)]
pub(crate) fn test_skill(md: &str) -> Skill {
    parse(md, None, Source::User, None, vec![], None).unwrap()
}

/// The skill the rules pick for a request: personal first, then team, then
/// built-in.
pub fn find_for_request<'a>(text: &str, skills: &'a [Skill]) -> Option<&'a Skill> {
    skills.iter().rev().find(|s| s.picks(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("edwin-skills-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(dir: &Path, rel: &str, text: &str) {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    const ROOMS: &str = "---
name: room-booking
description: 사내 포털에서 회의실 예약 현황을 조회한다.
edwin:
  title: 회의실 예약 현황
  version: 1.0.0
  owner: 사내도구팀
  match: [\"회의실\", \"(예약|현황|빈)\"]
  examples: [\"이번 주 회의실 예약 현황 알려줘\"]
  sites: [portal.corp.example.com, \"*.corp.example.com\"]
  start: https://portal.corp.example.com/rooms
---
# 회의실

references/rooms.md를 읽는다.
";

    #[test]
    fn built_in_skills_are_valid() {
        let (skills, errors) = catalog(&Dirs::default());
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(skills.len(), BUILT_IN.len());
        for s in &skills {
            if !s.is_guide() {
                // Agent skills only read public pages: no login, no changes.
                assert!(s.read_only() && s.guide.is_none(), "{}", s.name);
                assert!(
                    !s.body.is_empty() && !s.meta.examples.is_empty(),
                    "{}",
                    s.name
                );
                continue;
            }
            let g = s.guide.as_ref().unwrap();
            assert_eq!(g.id, s.name);
            let site = if g.surface == guide::Surface::Desktop {
                "Windows"
            } else if s.name.starts_with("github-") {
                "github.com"
            } else {
                "www.w3schools.com"
            };
            assert_eq!(g.site, site);
            for step in &g.steps {
                assert!(
                    !step.title.is_empty() && !step.body.is_empty(),
                    "{}",
                    s.name
                );
            }
        }
    }

    #[test]
    fn picks_skills_from_requests() {
        let (skills, _) = catalog(&Dirs::default());
        let pick = |t: &str| find_for_request(t, &skills).map(|s| s.name.as_str());
        assert_eq!(
            pick("GitHub에 저장소 만드는 법 알려줘"),
            Some("github-new-repo")
        );
        assert_eq!(pick("opencode 설치하는 법 알려줘"), Some("opencode-start"));
        assert_eq!(pick("터미널 어떻게 열어?"), Some("opencode-start"));
        assert_eq!(
            pick(".claude/settings.json 고치는 법 알려줘"),
            Some("claude-settings")
        );
        assert_eq!(pick("Claude Code 권한 설정 방법"), Some("claude-settings"));
        assert_eq!(
            pick("터미널이랑 명령 프롬프트 차이가 뭐예요?"),
            Some("tech-terms")
        );
        assert_eq!(
            pick("깃허브 페이지로 웹사이트 올리는 법"),
            Some("github-pages")
        );
        assert_eq!(
            pick("GitHub Actions 워크플로 처음 만드는 방법 알려줘"),
            Some("github-actions")
        );
        assert_eq!(
            pick("웹페이지 처음 만들어 보고 싶어 알려줘"),
            Some("first-web-page")
        );
        assert_eq!(pick("HTML이 뭐야?"), Some("tech-terms"));
        assert_eq!(pick("깃허브랑 깃 차이가 뭐예요"), Some("tech-terms"));
        assert_eq!(
            pick("TypeError: x is not a function 이 에러 무슨 뜻이야"),
            Some("error-explainer")
        );
        assert_eq!(
            pick("npm install이 안 돼요 도와줘"),
            Some("error-explainer")
        );
        // GitHub guides keep their requests.
        assert_eq!(
            pick("GitHub Pages로 웹사이트 만드는 방법"),
            Some("github-pages")
        );
        // Not asking for guidance, or no skill for it.
        assert_eq!(pick("GitHub에 저장소 만들어줘"), None);
        assert_eq!(pick("이 PC에서 FolderAI를 빌드할 수 있게 준비해줘"), None);
        assert_eq!(pick("이번 주에 실패한 Actions를 모아줘"), None);
        assert_eq!(pick("날씨 알려줘"), None);
        // Tasks to be done, and words that only contain a keyword.
        assert_eq!(pick("이번 주 실패한 Actions 알려줘"), None);
        assert_eq!(pick("이 웹사이트 요약해서 알려줘"), None);
        assert_eq!(pick("이번 달 리포트 새로 만드는 법 알려줘"), None);
        assert_eq!(pick("weekly report 만드는 법 알려줘"), None);
        assert_eq!(pick("news 페이지 만드는 법 알려줘"), None);
        assert_eq!(pick("transactions 정리하는 방법 알려줘"), None);
        assert_eq!(pick("새 repo 만드는 법 알려줘"), Some("github-new-repo"));
        assert_eq!(pick("CI를 처음 설정하는 방법"), Some("github-actions"));
        assert_eq!(pick("네이버 웹사이트에서 예약하는 방법 알려줘"), None);
        assert_eq!(pick("새 레포트 만드는 법"), None);
        assert_eq!(pick("엑셀 자동화하는 방법"), None);
        assert_eq!(pick("GitHub으로 웹사이트 만드는 법"), Some("github-pages"));
        assert_eq!(
            pick("깃허브 저장소 자동 배포하는 방법"),
            Some("github-actions")
        );
        assert_eq!(pick("새 레포 만드는 법"), Some("github-new-repo"));
        assert_eq!(
            pick("깃허브에 저장소 만드는 거 알려줘"),
            Some("github-new-repo")
        );
        assert_eq!(pick("GitHub Pages 설정 안내해줘"), Some("github-pages"));
        assert_eq!(
            pick(
                "github.com 에서 새로운 repo 만들어서 github pages 배포하는 것을 가이드하는 시나리오를 만들어줘"
            ),
            Some("github-new-repo-pages")
        );
        assert_eq!(
            pick("저장소를 생성하고 HTML을 GitHub Pages에 올리는 방법"),
            Some("github-new-repo-pages")
        );
        assert_eq!(
            pick("기존 저장소에서 GitHub Pages 만드는 법"),
            Some("github-pages")
        );
        assert_eq!(pick("새 repo 만들고 GitHub Pages에 배포해줘"), None);
        assert_eq!(
            pick("Actions 실행 내역 보는 법 알려줘"),
            Some("github-actions")
        );
        for s in &skills {
            for e in &s.meta.examples {
                assert_eq!(pick(e), Some(s.name.as_str()), "{e}");
            }
        }
    }

    #[test]
    fn loads_folders_in_order() {
        let team = temp_dir();
        let user = temp_dir();
        let guides = temp_dir();
        write(&team, "room-booking/SKILL.md", ROOMS);
        write(&team, "room-booking/references/rooms.md", "3층: 301, 302");
        write(
            &user,
            "github-pages/SKILL.md",
            &BUILT_IN[1]
                .1
                .replace("GitHub Pages로 웹사이트 게시하기", "사내판"),
        );
        write(&user, "github-pages/guide.json", BUILT_IN[1].2.unwrap());
        write(
            &user,
            "broken/SKILL.md",
            "---\nname: broken\ndescription: x\nedwin:\n  owner: 팀\n  tools: [shell]\n---\n",
        );
        write(&user, "not-a-skill/readme.txt", "x");
        write(
            &guides,
            "old.json",
            r#"{"id":"old-guide","title":"옛 가이드","summary":"s","start":"https://intra.example/x","steps":[{"title":"t","body":"b"}]}"#,
        );
        let team_dirs = [team.clone()];
        let disabled = ["github-actions".to_string()];
        let (skills, errors) = catalog(&Dirs {
            team: &team_dirs,
            legacy_guides: Some(&guides),
            user: Some(&user),
            disabled: &disabled,
        });
        for d in [&team, &user, &guides] {
            std::fs::remove_dir_all(d).ok();
        }
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(
            errors
                .iter()
                .any(|e| e.contains("shell") && e.contains("문의: 팀"))
        );
        assert!(errors.iter().any(|e| e.contains("내장 스킬 github-pages")));
        let names: Vec<_> = skills.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "github-new-repo",
                "first-web-page",
                "github-new-repo-pages",
                "opencode-start",
                "claude-settings",
                "tech-terms",
                "error-explainer",
                "room-booking",
                "old-guide",
                "github-pages"
            ]
        );
        let pages = skills.iter().find(|s| s.name == "github-pages").unwrap();
        assert_eq!((pages.title(), pages.source), ("사내판", Source::User));
        let rooms = skills.iter().find(|s| s.name == "room-booking").unwrap();
        assert_eq!(rooms.source, Source::Team);
        assert!(rooms.read_only());
        assert_eq!(rooms.references, ["references/rooms.md"]);
        assert_eq!(rooms.site(), "portal.corp.example.com");
        assert_eq!(
            find_for_request("내일 빈 회의실 찾아줘", &skills).map(|s| s.name.as_str()),
            Some("room-booking")
        );
    }

    #[test]
    fn reads_only_listed_references() {
        let dir = temp_dir();
        write(&dir, "room-booking/SKILL.md", ROOMS);
        write(&dir, "room-booking/references/rooms.md", "3층: 301, 302");
        write(&dir, "secret.txt", "no");
        let s = load_folder(&dir.join("room-booking"), Source::User).unwrap();
        let ok = s.read_reference("references/rooms.md");
        let escape = s.read_reference("../secret.txt");
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(ok.unwrap(), "3층: 301, 302");
        assert!(escape.is_err());
    }

    #[test]
    fn refuses_large_skill_md() {
        let dir = temp_dir();
        write(
            &dir,
            "big/SKILL.md",
            &format!(
                "---\nname: big\ndescription: d\n---\n{}",
                "x".repeat(MAX_SKILL_MD as usize)
            ),
        );
        let r = load_folder(&dir.join("big"), Source::User);
        std::fs::remove_dir_all(&dir).ok();
        assert!(r.unwrap_err().0.contains("KiB"));
    }

    #[cfg(unix)]
    #[test]
    fn refuses_symlinked_skill_md() {
        let dir = temp_dir();
        write(&dir, "real.md", ROOMS);
        std::fs::create_dir_all(dir.join("room-booking")).unwrap();
        std::os::unix::fs::symlink(dir.join("real.md"), dir.join("room-booking/SKILL.md")).unwrap();
        let r = load_folder(&dir.join("room-booking"), Source::User);
        std::fs::remove_dir_all(&dir).ok();
        assert!(r.unwrap_err().0.contains("심볼릭"));
    }

    #[test]
    fn sites() {
        let s = parse(ROOMS, None, Source::User, None, vec![], None).unwrap();
        assert!(s.site_allowed("portal.corp.example.com"));
        assert!(s.site_allowed("Wiki.Corp.Example.com"));
        assert!(!s.site_allowed("corp.example.com.evil.io"));
        assert!(!s.site_allowed("example.com"));
    }

    #[test]
    fn rejects_bad_skills() {
        let err = |md: &str, folder: Option<&str>| {
            parse(md, None, Source::User, None, vec![], folder)
                .unwrap_err()
                .0
        };
        let base = |edwin: &str| format!("---\nname: a-skill\ndescription: d\n{edwin}---\nbody\n");
        assert!(err("no front", None).contains("frontmatter"));
        assert!(err(&base(""), Some("other")).contains("폴더"));
        assert!(err(&base("edwin:\n  titel: x\n"), None).contains("titel"));
        assert!(err(&base("extra: 1\n"), None).contains("extra"));
        assert!(err(&base("edwin:\n  match: [\"(\"]\n"), None).contains("정규식"));
        assert!(err(&base("edwin:\n  match: [\"a|\"]\n"), None).contains("빈 문자열"));
        assert!(err(&base("edwin:\n  match: [\".*\"]\n"), None).contains("빈 문자열"));
        assert!(err(&base("edwin:\n  version: one\n"), None).contains("semver"));
        assert!(err(&base("edwin:\n  sites: [\"https://a.com\"]\n"), None).contains("sites"));
        assert!(
            err(
                &base("edwin:\n  sites: [a.com]\n  start: https://b.com/\n"),
                None
            )
            .contains("start")
        );
        assert!(
            err(
                &base("edwin:\n  match: [회의실]\n  examples: [날씨]\n"),
                None
            )
            .contains("examples")
        );
        let ok = |md: &str, guide: &str| {
            parse(md, Some(guide), Source::User, None, vec![], None).unwrap()
        };
        let tour =
            r#"{"start":"https://x.example/","steps":[{"title":"t","body":"b","page":"/(a)\\1"}]}"#;
        let s = ok(
            &base("edwin:\n  kind: guide\n  match: [회의실]\n  examples: [회의실 예약]\n"),
            tour,
        );
        assert_eq!(s.warnings.len(), 2, "{:?}", s.warnings);
        assert!(s.warnings.iter().any(|w| w.contains("회의실 예약")));
        assert!(s.warnings.iter().any(|w| w.contains("page")));
        assert!(err(&base("edwin:\n  kind: guide\n"), None).contains("guide.json"));
        assert!(err(&base("edwin:\n  category: \"  \"\n"), None).contains("category"));
        let long = format!("edwin:\n  category: {}\n", "가".repeat(41));
        assert!(err(&base(&long), None).contains("category"));
        let s = parse(
            &base("edwin:\n  category: \" 사내 포털 \"\n"),
            None,
            Source::User,
            None,
            vec![],
            None,
        )
        .unwrap();
        assert_eq!(s.meta.category.as_deref(), Some("사내 포털"));
        assert!(err("---\nname: Bad_Name\ndescription: d\n---\n", None).contains("name"));
        // Standard fields are fine.
        parse(
            "---\nname: a-skill\ndescription: d\nlicense: MIT\nmetadata:\n  team: x\n---\n",
            None,
            Source::User,
            None,
            vec![],
            None,
        )
        .unwrap();
    }
}
