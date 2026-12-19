//! Results shown while the user types: local repositories, matched loosely
//! and ranked by how often they were opened, plus opening one in an editor,
//! a terminal or the file manager. Skills are searched in [`crate::skill::search`]
//! with the same matcher and usage log.

use crate::repos::{self, LocalRepo};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoHit {
    pub name: String,
    pub path: String,
    /// Parent folder, with the home folder shortened to `~`.
    pub dir: String,
    pub web_url: Option<String>,
    /// Char indices of `name` that matched, for highlighting.
    pub highlight: Vec<usize>,
    /// On the scale of skill hits, so both lists can be ordered together.
    pub score: i32,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
struct Usage {
    count: u32,
    /// Seconds since the Unix epoch.
    last: u64,
}

/// How often and how recently launcher entries were used, kept in one file.
/// Repositories are keyed by path, skills by `skill:<name>`.
pub struct UsageLog {
    entries: Mutex<HashMap<String, Usage>>,
    path: Option<PathBuf>,
}

impl UsageLog {
    pub fn new(path: Option<PathBuf>) -> Arc<Self> {
        let entries = path
            .as_deref()
            .and_then(|p| crate::settings::read_json(p).0)
            .unwrap_or_default();
        Arc::new(Self {
            entries: Mutex::new(entries),
            path,
        })
    }

    pub fn record(&self, key: &str) {
        let entries = {
            let mut e = self.entries.lock().unwrap();
            let u = e.entry(key.to_string()).or_default();
            u.count += 1;
            u.last = now_secs();
            e.clone()
        };
        if let Some(p) = &self.path {
            let _ = crate::settings::write_atomic(
                p,
                serde_json::to_string(&entries)
                    .unwrap_or_default()
                    .as_bytes(),
            );
        }
    }

    /// Score added to a used entry: up to 120 for the count, 40 for use
    /// within a day, 20 within a week. Zero when never used.
    pub fn boost(&self, key: &str) -> i32 {
        let Some(u) = self.entries.lock().unwrap().get(key).copied() else {
            return 0;
        };
        let age = now_secs().saturating_sub(u.last);
        u.count.min(10) as i32 * 12
            + if age < 86_400 {
                40
            } else if age < 7 * 86_400 {
                20
            } else {
                0
            }
    }
}

#[derive(Default)]
struct State {
    repos: Vec<LocalRepo>,
    scanned_at: Option<Instant>,
    scanning: bool,
    rescan: Option<Vec<PathBuf>>,
}

/// Repositories found on disk, kept in memory so each keystroke is instant.
pub struct RepoIndex {
    state: Mutex<State>,
    usage: Arc<UsageLog>,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn key(path: &Path) -> String {
    let s = path.display().to_string();
    if cfg!(windows) { s.to_lowercase() } else { s }
}

impl RepoIndex {
    pub fn new(usage: Arc<UsageLog>) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(State::default()),
            usage,
        })
    }

    /// No scan has finished yet.
    pub fn indexing(&self) -> bool {
        self.state.lock().unwrap().scanned_at.is_none()
    }

    /// Rescan in the background when the last scan is older than `max_age`
    /// (always when `max_age` is zero); `done` runs after a scan.
    pub fn refresh(
        self: &Arc<Self>,
        roots: Vec<PathBuf>,
        max_age: Duration,
        done: impl FnOnce() + Send + 'static,
    ) {
        {
            let mut s = self.state.lock().unwrap();
            let fresh = s
                .scanned_at
                .is_some_and(|t| !max_age.is_zero() && t.elapsed() < max_age);
            if s.scanning {
                // The running scan may use old roots: scan again when it ends.
                if max_age.is_zero() {
                    s.rescan = Some(roots);
                }
                return;
            }
            if fresh {
                return;
            }
            s.scanning = true;
        }
        let me = self.clone();
        std::thread::spawn(move || me.scan_until_current(roots, done));
    }

    fn scan_until_current(&self, mut roots: Vec<PathBuf>, done: impl FnOnce()) {
        loop {
            let found = repos::scan(&roots);
            let mut s = self.state.lock().unwrap();
            s.repos = found;
            s.scanned_at = Some(Instant::now());
            match s.rescan.take() {
                Some(next) => roots = next,
                None => {
                    s.scanning = false;
                    break;
                }
            }
        }
        done();
    }

    pub fn get(&self, path: &str) -> Option<LocalRepo> {
        let k = key(Path::new(path));
        self.state
            .lock()
            .unwrap()
            .repos
            .iter()
            .find(|r| key(&r.path) == k)
            .cloned()
    }

    pub fn record_open(&self, path: &Path) {
        self.usage.record(&key(path));
    }

    /// The best matches for `query`; with an empty query, every repository,
    /// most used first.
    pub fn search(&self, query: &str, limit: usize) -> Vec<RepoHit> {
        let s = self.state.lock().unwrap();
        let all = query.trim().is_empty();
        let mut scored: Vec<(i32, &LocalRepo, Vec<usize>)> = s
            .repos
            .iter()
            .filter_map(|r| {
                let (score, hl) = if all {
                    (0, vec![])
                } else {
                    match_repo(r, query)?
                };
                Some((score + self.usage.boost(&key(&r.path)), r, hl))
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.modified.cmp(&a.1.modified)));
        scored
            .into_iter()
            .take(limit)
            .map(|(score, r, highlight)| RepoHit {
                name: r.name.clone(),
                path: r.path.display().to_string(),
                dir: short_dir(&r.path),
                web_url: r.remote.as_deref().and_then(web_url),
                highlight,
                score,
            })
            .collect()
    }
}

fn short_dir(path: &Path) -> String {
    short_dir_in(path, dirs::home_dir().as_deref())
}

fn short_dir_in(path: &Path, home: Option<&Path>) -> String {
    let parent = path.parent().unwrap_or(path).display().to_string();
    match home.map(|h| h.display().to_string()) {
        Some(h)
            if parent
                .get(..h.len())
                .is_some_and(|p| p.eq_ignore_ascii_case(&h)) =>
        {
            format!("~{}", &parent[h.len()..])
        }
        _ => parent,
    }
}

/// Browser address of a remote: `git@host:o/r.git` or `https://host/o/r.git`.
pub fn web_url(remote: &str) -> Option<String> {
    let r = remote.trim().trim_end_matches('/').trim_end_matches(".git");
    let (host, path) = if let Some(rest) = r.strip_prefix("git@") {
        rest.split_once(':')?
    } else {
        let rest = r
            .strip_prefix("https://")
            .or_else(|| r.strip_prefix("http://"))
            .or_else(|| r.strip_prefix("ssh://"))?;
        let (authority, path) = rest.split_once('/')?;
        let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        (host.split(':').next()?, path)
    };
    (!host.is_empty() && !path.is_empty()).then(|| format!("https://{host}/{path}"))
}

/// Score of `repo` for `query`, and the matched chars of its name.
fn match_repo(repo: &LocalRepo, query: &str) -> Option<(i32, Vec<usize>)> {
    let remote_name = repo.remote.as_deref().and_then(|u| {
        u.trim_end_matches('/')
            .trim_end_matches(".git")
            .rsplit(['/', ':'])
            .next()
            .map(str::to_string)
    });
    let by_name = |q: &str, loose: bool| fuzzy(&repo.name, q, loose);
    let by_remote = |q: &str, loose: bool| {
        remote_name
            .as_deref()
            .and_then(|n| fuzzy(n, q, loose))
            .map(|(s, _)| (s - 50, vec![]))
    };
    let best = |q: &str, loose: bool| match (by_name(q, loose), by_remote(q, loose)) {
        (Some(a), Some(b)) => Some(if b.0 > a.0 { b } else { a }),
        (a, b) => a.or(b),
    };
    if let Some(hit) = best(query, true) {
        return Some(hit);
    }
    // A sentence such as "FolderAI를 빌드해줘": try its words, strictly.
    query
        .split_whitespace()
        .filter_map(|w| {
            let w: String = if w.starts_with(|c: char| c.is_ascii_alphanumeric()) {
                w.chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || "-_.".contains(*c))
                    .collect()
            } else {
                w.to_string()
            };
            (w.chars().count() >= 3).then_some(w)
        })
        .filter_map(|w| best(&w, false))
        .map(|(s, hl)| (s - 300, hl))
        .max_by_key(|h| h.0)
}

/// Match `query` against `name`, ignoring case and punctuation. `loose`
/// also accepts the query's letters in order with gaps.
pub(crate) fn fuzzy(name: &str, query: &str, loose: bool) -> Option<(i32, Vec<usize>)> {
    let q: Vec<char> = query
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();
    if q.is_empty() {
        return None;
    }
    let orig: Vec<char> = name.chars().collect();
    // (index in `name`, lowercased char, starts a word)
    let mut n: Vec<(usize, char, bool)> = Vec::new();
    for (i, &c) in orig.iter().enumerate() {
        if !c.is_alphanumeric() {
            continue;
        }
        let boundary = i == 0
            || !orig[i - 1].is_alphanumeric()
            || (c.is_uppercase() && orig[i - 1].is_lowercase());
        for l in c.to_lowercase() {
            n.push((i, l, boundary));
        }
    }
    if q.len() > n.len() {
        return None;
    }
    let chars: Vec<char> = n.iter().map(|x| x.1).collect();
    if let Some(start) = chars.windows(q.len()).position(|w| w == q.as_slice()) {
        let mut score = 600 - start as i32 - (n.len() - q.len()) as i32;
        if start == 0 {
            score += 200;
            if q.len() == n.len() {
                score += 200;
            }
        } else if n[start].2 {
            score += 60;
        }
        let hl = n[start..start + q.len()].iter().map(|x| x.0).collect();
        return Some((score, dedup(hl)));
    }
    if !loose || q.len() < 2 {
        return None;
    }
    let mut hl = Vec::new();
    let mut score = 300;
    let mut qi = 0;
    let mut last: Option<usize> = None;
    for (j, &(i, c, boundary)) in n.iter().enumerate() {
        if qi < q.len() && c == q[qi] {
            if boundary {
                score += 15;
            }
            match last {
                Some(l) if l + 1 == j => score += 10,
                Some(l) => score -= (j - l - 1).min(10) as i32,
                None => score -= j.min(10) as i32,
            }
            last = Some(j);
            hl.push(i);
            qi += 1;
        }
    }
    (qi == q.len()).then(|| (score, dedup(hl)))
}

fn dedup(mut v: Vec<usize>) -> Vec<usize> {
    v.dedup();
    v
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OpenWith {
    Editor,
    Terminal,
}

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The first of `names` found on `path_env`.
fn which(names: &[&str], path_env: Option<&OsString>) -> Option<PathBuf> {
    let path = path_env.cloned().or_else(|| std::env::var_os("PATH"))?;
    std::env::split_paths(&path)
        .find_map(|dir| names.iter().map(|n| dir.join(n)).find(|p| p.is_file()))
}

/// Open `dir` in a code editor or a terminal. Returns what was opened, or
/// Err when no such program was found.
pub fn open_with(
    dir: &Path,
    with: OpenWith,
    path_env: Option<&OsString>,
) -> Result<String, String> {
    use std::process::{Command, Stdio};
    let spawn = |mut cmd: Command, label: &str| {
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(p) = path_env {
            cmd.env("PATH", p);
        }
        cmd.spawn()
            .map(|_| label.to_string())
            .map_err(|e| format!("{label}을(를) 실행할 수 없습니다: {e}"))
    };
    match with {
        OpenWith::Editor => {
            let editors: &[(&str, &str)] = if cfg!(windows) {
                &[
                    ("code.cmd", "VS Code"),
                    ("cursor.cmd", "Cursor"),
                    ("windsurf.cmd", "Windsurf"),
                    ("zed.exe", "Zed"),
                ]
            } else {
                &[
                    ("code", "VS Code"),
                    ("cursor", "Cursor"),
                    ("windsurf", "Windsurf"),
                    ("zed", "Zed"),
                ]
            };
            let (exe, label) = editors
                .iter()
                .find_map(|(n, l)| which(&[n], path_env).map(|p| (p, *l)))
                .ok_or("코드 편집기(VS Code, Cursor 등)를 찾지 못했습니다")?;
            let mut cmd = Command::new(exe);
            cmd.arg(dir);
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(CREATE_NO_WINDOW);
            }
            spawn(cmd, label)
        }
        OpenWith::Terminal => {
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                if let Some(wt) = which(&["wt.exe"], path_env) {
                    // wt splits its arguments at ';' into subcommands.
                    let mut cmd = Command::new(wt);
                    cmd.current_dir(dir).args(["-d", "."]);
                    return spawn(cmd, "Windows 터미널");
                }
                const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
                let mut cmd = Command::new("powershell.exe");
                cmd.arg("-NoExit").current_dir(dir);
                cmd.creation_flags(CREATE_NEW_CONSOLE);
                spawn(cmd, "PowerShell")
            }
            #[cfg(target_os = "macos")]
            {
                let mut cmd = Command::new("open");
                cmd.args(["-a", "Terminal"]).arg(dir);
                spawn(cmd, "터미널")
            }
            #[cfg(all(unix, not(target_os = "macos")))]
            {
                let mut cmd = Command::new("x-terminal-emulator");
                cmd.current_dir(dir);
                spawn(cmd, "터미널")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(name: &str, remote: Option<&str>) -> LocalRepo {
        LocalRepo {
            name: name.into(),
            path: PathBuf::from(format!("/r/{name}")),
            remote: remote.map(str::to_string),
            modified: None,
        }
    }

    #[test]
    fn ranks_exact_prefix_then_fuzzy() {
        let idx = RepoIndex::new(UsageLog::new(None));
        idx.state.lock().unwrap().repos = vec![
            repo("my-edwin-fork", None),
            repo("edwin", None),
            repo("EdgeWindow", None),
            repo("unrelated", None),
        ];
        let hits = idx.search("edwin", 10);
        let names: Vec<_> = hits.iter().map(|h| h.name.as_str()).collect();
        assert_eq!(names, ["edwin", "my-edwin-fork", "EdgeWindow"]);
        assert_eq!(hits[0].highlight, [0, 1, 2, 3, 4]);
        assert!(idx.search("zzz", 10).is_empty());
    }

    #[test]
    fn matches_punctuation_camel_case_and_sentences() {
        assert!(fuzzy("folder-ai", "folderai", true).is_some());
        assert!(fuzzy("FolderAI", "fai", true).is_some());
        assert!(fuzzy("FolderAI", "fai", false).is_none());
        let r = repo("FolderAI", None);
        assert!(match_repo(&r, "FolderAI를 빌드해줘").is_some());
        assert!(match_repo(&r, "오늘 날씨 알려줘").is_none());
        let checkout = repo("checkout", Some("git@github.com:me/FolderAI.git"));
        assert!(match_repo(&checkout, "folderai").is_some());
    }

    #[test]
    fn refresh_during_a_scan_rescans_with_new_roots() {
        let tmp = std::env::temp_dir().join(format!("edwin-rescan-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(tmp.join("queued").join(".git")).unwrap();
        let idx = RepoIndex::new(UsageLog::new(None));
        idx.state.lock().unwrap().scanning = true;
        idx.refresh(vec![tmp.clone()], Duration::ZERO, || {});
        idx.scan_until_current(Vec::new(), || {});
        let s = idx.state.lock().unwrap();
        assert!(!s.scanning && s.rescan.is_none());
        assert_eq!(s.repos.len(), 1);
        assert_eq!(s.repos[0].name, "queued");
        drop(s);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn usage_lifts_a_repo() {
        let idx = RepoIndex::new(UsageLog::new(None));
        idx.state.lock().unwrap().repos = vec![repo("api-server", None), repo("api-client", None)];
        assert_eq!(idx.search("api", 2)[0].name, "api-server");
        // Without a query: every repository, the used one first.
        assert_eq!(idx.search(" ", 5).len(), 2);
        idx.record_open(Path::new("/r/api-client"));
        let hits = idx.search("api", 2);
        assert_eq!(hits[0].name, "api-client");
        assert!(hits[0].score > hits[1].score && hits[1].score > 700);
        assert_eq!(idx.search("", 1)[0].name, "api-client");
    }

    #[test]
    fn usage_log_keeps_repos_and_skills_in_one_file() {
        let path = std::env::temp_dir().join(format!("edwin-usage-{}.json", uuid::Uuid::new_v4()));
        // As written before skills were logged: repositories by path.
        std::fs::write(&path, r#"{"/r/api-client":{"count":3,"last":0}}"#).unwrap();
        let log = UsageLog::new(Some(path.clone()));
        assert_eq!(log.boost("/r/api-client"), 36);
        assert_eq!(log.boost("skill:tech-terms"), 0);
        log.record("skill:tech-terms");
        let again = UsageLog::new(Some(path.clone()));
        assert_eq!(again.boost("skill:tech-terms"), 12 + 40);
        assert_eq!(again.boost("/r/api-client"), 36);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn shortens_home_without_splitting_chars() {
        let home = Path::new("D:/프로젝트");
        assert_eq!(
            short_dir_in(Path::new("D:/프로젝트/앱/repo"), Some(home)),
            "~/앱"
        );
        assert_eq!(
            short_dir_in(Path::new("C:/가나/repo"), Some(Path::new("C:/ab"))),
            "C:/가나"
        );
    }

    #[test]
    fn web_urls() {
        assert_eq!(
            web_url("git@github.com:me/x.git").as_deref(),
            Some("https://github.com/me/x")
        );
        assert_eq!(
            web_url("https://github.com/me/x").as_deref(),
            Some("https://github.com/me/x")
        );
        assert_eq!(
            web_url("https://user@ghe.corp:8443/o/r.git").as_deref(),
            Some("https://ghe.corp/o/r")
        );
        assert_eq!(web_url("/local/path"), None);
    }
}
