//! Searching what the launcher can run: the built-in tasks and the loaded
//! skills, by title, name, category, description, examples and site.
//!
//! Korean is matched by keystroke, so results stay put while a syllable is
//! still being composed ("젖" on the way to "저장소"), and by initial
//! consonants ("ㅈㅈㅅ").

use super::{Kind, Skill, Source};
use crate::context::Context;
use crate::intent;
use crate::launcher::{UsageLog, fuzzy};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};

const TASK_CATEGORY: &str = "기본 기능";
/// Lifts the skill the rules would run above every text match.
const PICKED_BONUS: i32 = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum HitKind {
    Guide,
    Agent,
    /// A task built into Edwin, not a skill.
    Task,
}

/// What to search for a query.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    /// A few of the best skills and repositories.
    #[default]
    All,
    /// The whole skill catalog.
    Skills,
    Repos,
}

/// A skill or built-in task as the launcher lists it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillHit {
    pub name: String,
    pub title: String,
    pub description: String,
    pub kind: HitKind,
    pub source: Source,
    /// Empty when the skill has none.
    pub category: String,
    pub version: Option<String>,
    pub owner: Option<String>,
    pub site: String,
    pub steps: Option<usize>,
    pub examples: Vec<String>,
    /// Char indices of `title` that matched, for highlighting.
    pub highlight: Vec<usize>,
    /// On the scale of repository hits.
    pub score: i32,
}

#[derive(Debug, Default)]
pub struct SkillSearch {
    pub hits: Vec<SkillHit>,
    /// Matches before the limit.
    pub matches: usize,
    /// Size of the catalog.
    pub total: usize,
    /// The skill the rules would run for the query.
    pub picked: Option<String>,
}

struct Task {
    name: &'static str,
    title: &'static str,
    description: &'static str,
    site: &'static str,
    examples: &'static [&'static str],
}

const TASKS: &[Task] = &[
    Task {
        name: intent::DEV_SETUP,
        title: "개발환경 셋업·빌드",
        description: "저장소가 요구하는 도구와 버전을 읽어 이 PC에 설치된 것과 비교하고, 부족한 도구를 승인받아 설치한 뒤 실제로 빌드해 본다. 저장소를 이 PC에서 빌드할 수 있게 준비할 때 쓴다.",
        site: "",
        examples: &[
            "이 PC에서 FolderAI를 빌드할 수 있게 준비해줘.",
            "FolderAI 개발환경 셋업해줘",
        ],
    },
    Task {
        name: intent::ACTIONS_FAILURES,
        title: "GitHub Actions 실패 조회",
        description: "연결된 GitHub 계정의 저장소에서 실패한 Actions 실행을 모아 워크플로, 실행 시각, 브랜치, 상세 링크와 함께 보여 준다. 오늘, 어제, 이번 주, 지난주, 이번 달, 최근 N일로 기간을 정할 수 있다.",
        site: "github.com",
        examples: &[
            "내 GitHub 프로젝트 중 이번 주에 실패한 Actions를 모아줘.",
            "어제 실패한 Actions 보여줘",
            "최근 3일 동안 실패한 워크플로 모아줘",
        ],
    },
    Task {
        name: intent::WEB_TASK,
        title: "웹 작업",
        description: "Edwin 전용 브라우저에서 사이트를 열어 읽고, 찾고, 검색해 요청한 일을 한다. 보내기·게시·제출·구매처럼 결과가 남는 동작은 설정에서 허용했을 때만, 실행 전에 확인받고 한다. 도구 호출을 지원하는 LLM 설정이 필요하다.",
        site: "",
        examples: &[
            "Hacker News 첫 페이지에서 인기 글 5개를 골라 한 줄씩 요약해줘.",
            "위키백과에서 러스트 언어 역사 요약해줘.",
            "사내 포털에서 이번 주 회의실 예약 현황 알려줘.",
        ],
    },
];

/// Key of a skill in the usage log.
fn usage_key(name: &str) -> String {
    format!("skill:{name}")
}

// ---- Korean keystrokes ------------------------------------------------------

const INITIAL: [char; 19] = [
    'ㄱ', 'ㄲ', 'ㄴ', 'ㄷ', 'ㄸ', 'ㄹ', 'ㅁ', 'ㅂ', 'ㅃ', 'ㅅ', 'ㅆ', 'ㅇ', 'ㅈ', 'ㅉ', 'ㅊ', 'ㅋ',
    'ㅌ', 'ㅍ', 'ㅎ',
];
const MEDIAL: [&str; 21] = [
    "ㅏ", "ㅐ", "ㅑ", "ㅒ", "ㅓ", "ㅔ", "ㅕ", "ㅖ", "ㅗ", "ㅗㅏ", "ㅗㅐ", "ㅗㅣ", "ㅛ", "ㅜ",
    "ㅜㅓ", "ㅜㅔ", "ㅜㅣ", "ㅠ", "ㅡ", "ㅡㅣ", "ㅣ",
];
const FINAL: [&str; 28] = [
    "", "ㄱ", "ㄲ", "ㄱㅅ", "ㄴ", "ㄴㅈ", "ㄴㅎ", "ㄷ", "ㄹ", "ㄹㄱ", "ㄹㅁ", "ㄹㅂ", "ㄹㅅ",
    "ㄹㅌ", "ㄹㅍ", "ㄹㅎ", "ㅁ", "ㅂ", "ㅂㅅ", "ㅅ", "ㅆ", "ㅇ", "ㅈ", "ㅊ", "ㅋ", "ㅌ", "ㅍ",
    "ㅎ",
];

/// Parts of a lone jamo the IME joined from two keys ("ㄳ", "ㅘ").
fn split_jamo(c: char) -> Option<&'static str> {
    Some(match c {
        'ㄳ' => "ㄱㅅ",
        'ㄵ' => "ㄴㅈ",
        'ㄶ' => "ㄴㅎ",
        'ㄺ' => "ㄹㄱ",
        'ㄻ' => "ㄹㅁ",
        'ㄼ' => "ㄹㅂ",
        'ㄽ' => "ㄹㅅ",
        'ㄾ' => "ㄹㅌ",
        'ㄿ' => "ㄹㅍ",
        'ㅀ' => "ㄹㅎ",
        'ㅄ' => "ㅂㅅ",
        'ㅘ' => "ㅗㅏ",
        'ㅙ' => "ㅗㅐ",
        'ㅚ' => "ㅗㅣ",
        'ㅝ' => "ㅜㅓ",
        'ㅞ' => "ㅜㅔ",
        'ㅟ' => "ㅜㅣ",
        'ㅢ' => "ㅡㅣ",
        _ => return None,
    })
}

/// Index of a precomposed Hangul syllable, from 가.
fn syllable(c: char) -> Option<usize> {
    ('가'..='힣')
        .contains(&c)
        .then(|| c as usize - '가' as usize)
}

/// One key of a text: the key, the char of the text it belongs to, and
/// whether it starts that char.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Key {
    key: char,
    at: usize,
    first: bool,
}

/// The keys that type the letters and digits of `text` on a two-set Korean
/// keyboard; other characters are left out and case is ignored.
fn keys(text: &str) -> Vec<Key> {
    let mut out = Vec::new();
    for (at, c) in text.chars().enumerate() {
        if !c.is_alphanumeric() {
            continue;
        }
        let start = out.len();
        if let Some(i) = syllable(c) {
            out.push(Key {
                key: INITIAL[i / 588],
                at,
                first: true,
            });
            for key in MEDIAL[i % 588 / 28].chars().chain(FINAL[i % 28].chars()) {
                out.push(Key {
                    key,
                    at,
                    first: false,
                });
            }
        } else if let Some(parts) = split_jamo(c) {
            // Each part may start a syllable of its own.
            out.extend(parts.chars().map(|key| Key {
                key,
                at,
                first: true,
            }));
        } else {
            out.extend(c.to_lowercase().map(|key| Key {
                key,
                at,
                first: false,
            }));
            out[start].first = true;
        }
    }
    out
}

fn key_string(text: &str) -> String {
    keys(text).iter().map(|k| k.key).collect()
}

/// The initial consonant of each syllable, other letters as they are.
fn initials(text: &str) -> Vec<(char, usize)> {
    let mut out = Vec::new();
    for (at, c) in text.chars().enumerate() {
        if !c.is_alphanumeric() {
            continue;
        }
        match syllable(c) {
            Some(i) => out.push((INITIAL[i / 588], at)),
            None => out.extend(c.to_lowercase().map(|l| (l, at))),
        }
    }
    out
}

fn dedup(mut v: Vec<usize>) -> Vec<usize> {
    v.sort_unstable();
    v.dedup();
    v
}

/// `query` typed so far is in `title`, starting at a syllable or letter.
fn match_keys(title: &[Key], word_starts: &[bool], query: &[char]) -> Option<(i32, Vec<usize>)> {
    if query.is_empty() || query.len() > title.len() {
        return None;
    }
    let start = (0..=title.len() - query.len()).find(|&p| {
        title[p].first
            && title[p..p + query.len()]
                .iter()
                .zip(query)
                .all(|(k, q)| k.key == *q)
    })?;
    let mut score = 540 - title[start].at as i32;
    if start == 0 {
        score += 200;
    } else if word_starts[title[start].at] {
        score += 60;
    }
    let hl = title[start..start + query.len()]
        .iter()
        .map(|k| k.at)
        .collect();
    Some((score, dedup(hl)))
}

/// `query` is only initial consonants and they are in `title` in a row.
fn match_initials(title: &str, query: &[char]) -> Option<(i32, Vec<usize>)> {
    if query.is_empty() || !query.iter().all(|c| INITIAL.contains(c)) {
        return None;
    }
    let t = initials(title);
    if query.len() > t.len() {
        return None;
    }
    let start = t
        .windows(query.len())
        .position(|w| w.iter().map(|x| x.0).eq(query.iter().copied()))?;
    let mut score = 450 - t[start].1 as i32;
    if start == 0 {
        score += 100;
    }
    let hl = t[start..start + query.len()].iter().map(|x| x.1).collect();
    Some((score, dedup(hl)))
}

// ---- catalog ----------------------------------------------------------------

struct Entry {
    /// The hit without a score or highlight.
    hit: SkillHit,
    title_keys: Vec<Key>,
    /// Per char of the title: it starts a word.
    word_starts: Vec<bool>,
    category: String,
    description: String,
    examples: Vec<String>,
    site: String,
}

impl Entry {
    fn new(hit: SkillHit) -> Self {
        let chars: Vec<char> = hit.title.chars().collect();
        let word_starts = (0..chars.len())
            .map(|i| i == 0 || !chars[i - 1].is_alphanumeric())
            .collect();
        Self {
            title_keys: keys(&hit.title),
            word_starts,
            category: key_string(&hit.category),
            description: key_string(&hit.description),
            examples: hit.examples.iter().map(|e| key_string(e)).collect(),
            site: hit.site.to_lowercase(),
            hit,
        }
    }

    fn task(t: &Task) -> Self {
        Self::new(SkillHit {
            name: t.name.into(),
            title: t.title.into(),
            description: t.description.into(),
            kind: HitKind::Task,
            source: Source::BuiltIn,
            category: TASK_CATEGORY.into(),
            version: None,
            owner: None,
            site: t.site.into(),
            steps: None,
            examples: t.examples.iter().map(|e| e.to_string()).collect(),
            highlight: vec![],
            score: 0,
        })
    }

    fn skill(s: &Skill) -> Self {
        Self::new(SkillHit {
            name: s.name.clone(),
            title: s.title().to_string(),
            description: s.description.clone(),
            kind: match s.meta.kind {
                Kind::Guide => HitKind::Guide,
                Kind::Agent => HitKind::Agent,
            },
            source: s.source,
            category: s.meta.category.clone().unwrap_or_default(),
            version: s.meta.version.clone(),
            owner: s.meta.owner.clone(),
            site: s.site(),
            steps: s.guide.as_ref().map(|g| g.steps.len()),
            examples: s.meta.examples.clone(),
            highlight: vec![],
            score: 0,
        })
    }

    /// The best match of the title alone.
    fn score_title(&self, word: &str, typed: &[char], loose: bool) -> Option<(i32, Vec<usize>)> {
        [
            fuzzy(&self.hit.title, word, loose),
            match_keys(&self.title_keys, &self.word_starts, typed),
            match_initials(&self.hit.title, typed),
        ]
        .into_iter()
        .flatten()
        .max_by_key(|m| m.0)
    }

    /// The best match of one word of the query in any field.
    fn score_word(&self, word: &str) -> Option<(i32, Vec<usize>)> {
        let typed: Vec<char> = key_string(word).chars().collect();
        if typed.is_empty() {
            return None;
        }
        let typed_str: String = typed.iter().collect();
        // Lone jamo would also match across syllables in running text
        // ("ㄱㅅ" in "약속"): they search the title only.
        let jamo = word
            .chars()
            .next()
            .is_some_and(|c| ('ㄱ'..='ㅣ').contains(&c));
        let has = |field: &str| !jamo && field.contains(&typed_str);
        let other = [
            fuzzy(&self.hit.name, word, true).map(|(s, _)| s - 80),
            (!self.category.is_empty() && has(&self.category)).then_some(350),
            has(&self.description).then_some(250),
            self.examples.iter().any(|e| has(e)).then_some(220),
            (!self.site.is_empty() && self.site.contains(&word.to_lowercase())).then_some(200),
        ]
        .into_iter()
        .flatten()
        .max()
        .map(|s| (s, vec![]));
        [self.score_title(word, &typed, true), other]
            .into_iter()
            .flatten()
            .max_by_key(|m| m.0)
    }

    /// Every word of `query` matches some field, or the whole query is in
    /// the title.
    fn score(&self, query: &str) -> Option<(i32, Vec<usize>)> {
        let words: Vec<&str> = query
            .split_whitespace()
            .filter(|w| w.chars().any(char::is_alphanumeric))
            .collect();
        let by_word = words
            .iter()
            .map(|w| self.score_word(w))
            .collect::<Option<Vec<_>>>()
            .filter(|m| !m.is_empty())
            .map(|m| {
                let score = m.iter().map(|x| x.0).sum::<i32>() / m.len() as i32;
                (score, dedup(m.into_iter().flat_map(|x| x.1).collect()))
            });
        if words.len() < 2 {
            return by_word;
        }
        let typed: Vec<char> = key_string(query).chars().collect();
        [by_word, self.score_title(query, &typed, false)]
            .into_iter()
            .flatten()
            .max_by_key(|m| m.0)
    }

    fn hit(&self, score: i32, highlight: Vec<usize>) -> SkillHit {
        SkillHit {
            highlight,
            score,
            ..self.hit.clone()
        }
    }
}

/// The catalog as last read from disk.
pub struct Loaded {
    pub skills: Vec<Skill>,
    /// Skills that could not be loaded, and warnings.
    pub errors: Vec<String>,
    entries: Vec<Entry>,
}

impl Loaded {
    fn new(
        skills: Vec<Skill>,
        errors: Vec<String>,
        edition: Option<&crate::edition::Edition>,
    ) -> Self {
        // A skill may take a task's name; it is then the one that runs.
        let entries = TASKS
            .iter()
            .filter(|t| edition.is_none_or(|e| e.allows_task(t.name)))
            .filter(|t| skills.iter().all(|s| s.name != t.name))
            .map(Entry::task)
            .chain(skills.iter().map(Entry::skill))
            .collect();
        Self {
            skills,
            errors,
            entries,
        }
    }

    /// Built-in tasks and skills.
    pub fn count(&self) -> usize {
        self.entries.len()
    }
}

/// The skill catalog kept in memory, so a keystroke does not read the disk.
pub struct SkillIndex {
    loaded: Mutex<Option<Arc<Loaded>>>,
    usage: Arc<UsageLog>,
}

impl SkillIndex {
    pub fn new(usage: Arc<UsageLog>) -> Self {
        Self {
            loaded: Mutex::new(None),
            usage,
        }
    }

    /// Read the skills again.
    pub fn reload(&self, ctx: &Context) -> Arc<Loaded> {
        let (skills, errors) = ctx.skill_catalog();
        let loaded = Arc::new(Loaded::new(skills, errors, ctx.edition()));
        *self.loaded.lock().unwrap() = Some(loaded.clone());
        loaded
    }

    /// Read the skills again at the next search.
    pub fn invalidate(&self) {
        *self.loaded.lock().unwrap() = None;
    }

    fn loaded(&self, ctx: &Context) -> Arc<Loaded> {
        let cached = self.loaded.lock().unwrap().clone();
        cached.unwrap_or_else(|| self.reload(ctx))
    }

    /// A skill or built-in task was started from the launcher.
    pub fn record(&self, name: &str) {
        self.usage.record(&usage_key(name));
    }

    pub fn search(&self, ctx: &Context, query: &str, scope: Scope) -> SkillSearch {
        let loaded = self.loaded(ctx);
        let total = loaded.count();
        let query = query.trim();
        let boost = |e: &Entry| self.usage.boost(&usage_key(&e.hit.name));
        let limit = match scope {
            Scope::Repos => {
                return SkillSearch {
                    total,
                    ..SkillSearch::default()
                };
            }
            Scope::Skills => 200,
            Scope::All if query.is_empty() => 5,
            Scope::All => 6,
        };
        let mut picked = None;
        let mut hits: Vec<SkillHit> = if query.is_empty() {
            loaded
                .entries
                .iter()
                .map(|e| e.hit(boost(e), vec![]))
                .collect()
        } else {
            if scope == Scope::All {
                picked =
                    crate::jobs::skill_for_request(query, &loaded.skills).map(|s| s.name.clone());
            }
            loaded
                .entries
                .iter()
                .filter_map(|e| {
                    let is_picked = picked.as_deref() == Some(e.hit.name.as_str());
                    let (score, hl) = match e.score(query) {
                        Some(m) => m,
                        None if is_picked => (0, vec![]),
                        None => return None,
                    };
                    let bonus = if is_picked { PICKED_BONUS } else { 0 };
                    Some(e.hit(score + boost(e) + bonus, hl))
                })
                .collect()
        };
        if query.is_empty() && scope == Scope::Skills {
            // The whole catalog, by category.
            let rank = |h: &SkillHit| match (h.kind, h.category.is_empty()) {
                (HitKind::Task, _) => 0,
                (_, false) => 1,
                (_, true) => 2,
            };
            hits.sort_by(|a, b| {
                (rank(a), &a.category, &a.title).cmp(&(rank(b), &b.category, &b.title))
            });
        } else {
            // Best first; without a query that is the most used. Stable, so
            // equal scores stay in catalog order.
            hits.sort_by_key(|h| std::cmp::Reverse(h.score));
        }
        let matches = hits.len();
        hits.truncate(limit);
        SkillSearch {
            hits,
            matches,
            total,
            picked,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{MemoryStore, Settings};

    fn ctx() -> Context {
        Context::new(
            Settings::default(),
            None,
            Arc::new(MemoryStore::default()),
            std::env::temp_dir(),
        )
    }

    fn names(r: &SkillSearch) -> Vec<&str> {
        r.hits.iter().map(|h| h.name.as_str()).collect()
    }

    #[test]
    fn types_korean_by_key() {
        assert_eq!(key_string("저장소"), "ㅈㅓㅈㅏㅇㅅㅗ");
        assert_eq!(key_string("젖"), "ㅈㅓㅈ");
        assert_eq!(key_string("과 값"), "ㄱㅗㅏㄱㅏㅂㅅ");
        assert_eq!(key_string("ㄳ GitHub-Pages"), "ㄱㅅgithubpages");
        let firsts: Vec<bool> = keys("가a").iter().map(|k| k.first).collect();
        assert_eq!(firsts, [true, false, true]);
    }

    #[test]
    fn finds_by_title_while_composing_and_by_initials() {
        let (idx, c) = (SkillIndex::new(UsageLog::new(None)), ctx());
        let find = |q: &str| idx.search(&c, q, Scope::Skills);
        let r = find("저장소");
        assert_eq!(names(&r)[0], "github-new-repo");
        assert_eq!(r.hits[0].highlight, [7, 8, 9]);
        // Half-typed syllables on the way to "저장소".
        for q in ["젖", "저자", "저장ㅅ"] {
            assert_eq!(names(&find(q))[0], "github-new-repo", "{q}");
        }
        let r = find("ㅈㅈㅅ");
        assert_eq!(names(&r), ["github-new-repo", "github-new-repo-pages"]);
        assert_eq!(r.hits[0].highlight, [7, 8, 9]);
        // The IME joins ㄱ and ㅅ: "환경 셋업", "게시하기"; not "약속" in a description.
        assert_eq!(names(&find("ㄳ")), [intent::DEV_SETUP, "github-pages"]);
        // A complete match beats a half-typed one.
        let r = find("웹");
        assert_eq!(names(&r)[0], intent::WEB_TASK);
        assert!(find("zzzz").hits.is_empty());
    }

    #[test]
    fn matches_other_fields_and_every_word() {
        let (idx, c) = (SkillIndex::new(UsageLog::new(None)), ctx());
        let find = |q: &str| idx.search(&c, q, Scope::Skills);
        let r = find("github");
        let mut found = names(&r);
        assert_eq!(found[0], "github-new-repo");
        found.sort();
        assert_eq!(
            found,
            [
                intent::ACTIONS_FAILURES,
                "github-actions",
                "github-new-repo",
                "github-new-repo-pages",
                "github-pages"
            ]
        );
        assert!(r.hits.iter().all(|h| h.score > 700));
        // Category, description, examples, site.
        let mut intro = names(&find("입문"))
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>();
        intro.sort();
        assert_eq!(
            intro,
            [
                "error-explainer",
                "first-web-page",
                "opencode-start",
                "tech-terms"
            ]
        );
        assert!(names(&find("비유")).contains(&"tech-terms"));
        assert!(names(&find("ENOENT")).contains(&"error-explainer"));
        assert!(names(&find("w3schools")).contains(&"first-web-page"));
        // Words in any order, each somewhere.
        assert_eq!(names(&find("게시 github")), ["github-pages"]);
        assert!(find("github zzzz").hits.is_empty());
        // The whole query in the title.
        assert_eq!(names(&find("github pages"))[0], "github-pages");
        assert_eq!(names(&find("pages"))[0], "github-pages");
        assert_eq!(
            names(&find("저장소 pages 배포"))[0],
            "github-new-repo-pages"
        );
        assert_eq!(r.total, TASKS.len() + 9);
        assert_eq!(r.matches, 5);
    }

    #[test]
    fn puts_the_skill_the_rules_pick_first() {
        let (idx, c) = (SkillIndex::new(UsageLog::new(None)), ctx());
        let r = idx.search(&c, "API가 뭐야?", Scope::All);
        assert_eq!(r.picked.as_deref(), Some("tech-terms"));
        assert_eq!(names(&r)[0], "tech-terms");
        assert!(r.hits[0].score >= PICKED_BONUS);
        // A built-in task: no skill is picked.
        let r = idx.search(&c, "이번 주에 실패한 Actions를 모아줘", Scope::All);
        assert_eq!(r.picked, None);
        // Only the mixed list predicts.
        assert_eq!(idx.search(&c, "API가 뭐야?", Scope::Skills).picked, None);
        let r = idx.search(&c, "API가 뭐야?", Scope::Repos);
        assert!(r.hits.is_empty() && r.total > 0);
    }

    #[test]
    fn lists_without_a_query() {
        let (idx, c) = (SkillIndex::new(UsageLog::new(None)), ctx());
        let r = idx.search(&c, "", Scope::All);
        assert_eq!(r.hits.len(), 5);
        assert_eq!(
            names(&r)[..3],
            [
                intent::DEV_SETUP,
                intent::ACTIONS_FAILURES,
                intent::WEB_TASK
            ]
        );
        idx.record("tech-terms");
        assert_eq!(names(&idx.search(&c, " ", Scope::All))[0], "tech-terms");

        let r = idx.search(&c, "", Scope::Skills);
        assert_eq!(r.hits.len(), r.total);
        let cats: Vec<&str> = r.hits.iter().map(|h| h.category.as_str()).collect();
        assert_eq!(
            cats,
            [
                TASK_CATEGORY,
                TASK_CATEGORY,
                TASK_CATEGORY,
                "AI 코딩 도구",
                "GitHub",
                "GitHub",
                "GitHub",
                "GitHub",
                "Windows 입문",
                "코딩 입문",
                "코딩 입문",
                "코딩 입문"
            ]
        );
        assert!(r.hits[..3].iter().all(|h| h.kind == HitKind::Task));
        assert_eq!(
            r.hits[3].title,
            "Claude Code 설정 파일(settings.json) 고치기"
        );
        assert_eq!(r.hits[4].title, "GitHub Actions 첫 워크플로 만들기");
    }

    #[test]
    fn a_skill_replaces_the_task_of_its_name() {
        let web = super::super::test_skill(
            "---\nname: web-task\ndescription: d\nedwin:\n  title: 내 웹 작업\n---\nbody\n",
        );
        let loaded = Loaded::new(vec![web], vec![], None);
        assert_eq!(loaded.count(), TASKS.len());
        let e = loaded.entries.iter().find(|e| e.hit.name == "web-task");
        assert_eq!(e.unwrap().hit.kind, HitKind::Agent);
    }

    #[test]
    fn hits_serialize_for_the_launcher() {
        let (idx, c) = (SkillIndex::new(UsageLog::new(None)), ctx());
        let r = idx.search(&c, "pages", Scope::All);
        let v = serde_json::to_value(&r.hits[0]).unwrap();
        assert_eq!(v["kind"], "guide");
        assert_eq!(v["source"], "builtIn");
        assert_eq!(v["category"], "GitHub");
        assert!(v["steps"].as_u64().unwrap() > 0);
        assert!(v["examples"].as_array().is_some_and(|e| !e.is_empty()));
        let task = idx.search(&c, "웹 작업", Scope::All);
        assert_eq!(serde_json::to_value(&task.hits[0]).unwrap()["kind"], "task");
    }
}
