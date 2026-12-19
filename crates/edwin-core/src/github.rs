//! GitHub REST calls for Actions run history. Works with github.com and
//! GitHub Enterprise Server (set the API base URL in settings).

use crate::model::FailedRun;
use chrono::{DateTime, Local, SecondsFormat, Utc};
use futures::StreamExt;
use serde::Deserialize;
use std::time::Duration;

#[derive(Debug, thiserror::Error)]
pub enum GhError {
    #[error("GitHub 인증이 필요하거나 토큰이 만료되었습니다")]
    Unauthorized,
    #[error("GitHub API 사용 한도를 넘었습니다 ({0} 이후 다시 시도)")]
    RateLimited(String),
    #[error("GitHub 응답 오류 {0}: {1}")]
    Http(u16, String),
    #[error("GitHub에 연결할 수 없습니다: {0}")]
    Network(String),
    #[error(
        "{0}에는 GitHub 토큰을 보낼 수 없습니다 (https가 아니거나 설정한 GitHub API 주소가 아님)"
    )]
    Refused(String),
}

#[derive(Debug, Clone)]
pub struct Client {
    http: reqwest::Client,
    api: String,
    token: String,
    origin: Option<String>,
}

#[derive(Debug, Deserialize)]
struct User {
    login: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Repo {
    pub full_name: String,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub disabled: bool,
}

#[derive(Debug, Deserialize)]
struct RunsPage {
    workflow_runs: Vec<Run>,
}

#[derive(Debug, Deserialize)]
struct Run {
    id: u64,
    name: Option<String>,
    display_title: Option<String>,
    head_branch: Option<String>,
    event: String,
    conclusion: Option<String>,
    run_number: u64,
    created_at: DateTime<Utc>,
    html_url: String,
}

pub enum RepoRuns {
    Runs(Vec<FailedRun>),
    /// Actions disabled or the token may not read them, with GitHub's reason.
    Skipped(Option<String>),
}

const FAILED_CONCLUSIONS: [&str; 3] = ["failure", "timed_out", "startup_failure"];

pub const DEFAULT_API: &str = "https://api.github.com";

/// The origin a token for API base `api` may go to: https, or http on this
/// PC or the local network (the rule LLM keys follow).
pub fn token_origin(api: &str) -> Option<String> {
    reqwest::Url::parse(api.trim())
        .ok()
        .filter(crate::llm::may_carry_key)
        .map(|u| u.origin().ascii_serialization())
}

/// Failed runs found, and the repositories that could not be checked.
#[derive(Debug, Default)]
pub struct FailedRuns {
    pub failures: Vec<FailedRun>,
    /// Actions unreadable, with the reason when GitHub gave one.
    pub skipped: Vec<String>,
    /// Not checked because the rate limit was hit.
    pub unchecked: Vec<String>,
    /// When the rate limit resets ("14:05"), if it was hit.
    pub limited: Option<String>,
}

/// `created:A..B` includes B; the period's end does not.
fn created_filter(since: DateTime<Local>, until: Option<DateTime<Local>>) -> String {
    let fmt = |t: DateTime<Local>| {
        t.with_timezone(&Utc)
            .to_rfc3339_opts(SecondsFormat::Secs, true)
    };
    match until {
        Some(u) => format!("{}..{}", fmt(since), fmt(u - chrono::Duration::seconds(1))),
        None => format!(">={}", fmt(since)),
    }
}

/// The "message" of a GitHub error body ("Resource protected by
/// organization SAML enforcement..."), or the body itself.
fn api_message(body: &str) -> String {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("message")?.as_str().map(str::to_string))
        .unwrap_or_else(|| body.trim().to_string())
}

/// Longest `retry-after` worth waiting for once before giving up.
const MAX_RETRY_WAIT: u64 = 60;

fn header<'a>(h: &'a reqwest::header::HeaderMap, name: &str) -> Option<&'a str> {
    h.get(name).and_then(|v| v.to_str().ok())
}

fn reset_time(h: &reqwest::header::HeaderMap) -> String {
    header(h, "x-ratelimit-reset")
        .and_then(|s| s.parse::<i64>().ok())
        .and_then(|t| DateTime::from_timestamp(t, 0))
        .map(|t| t.with_timezone(&Local).format("%H:%M").to_string())
        .unwrap_or_else(|| "잠시".into())
}

/// The web host for an API base ("https://api.github.com" -> "github.com",
/// "https://ghe.corp/api/v3" -> "ghe.corp"), used with `gh auth token`.
pub fn web_host(api: &str) -> String {
    let host = api
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap_or("github.com");
    if host == "api.github.com" {
        "github.com".into()
    } else {
        host.to_string()
    }
}

fn next_link(headers: &reqwest::header::HeaderMap) -> Option<String> {
    let link = headers.get("link")?.to_str().ok()?;
    link.split(',')
        .find(|p| p.contains("rel=\"next\""))
        .and_then(|p| {
            let start = p.find('<')? + 1;
            let end = p.find('>')?;
            Some(p[start..end].to_string())
        })
}

impl Client {
    pub fn new(http: reqwest::Client, api: &str, token: String) -> Self {
        Self {
            http,
            api: api.trim().trim_end_matches('/').to_string(),
            token,
            origin: token_origin(api),
        }
    }

    /// The token goes only to the API's own origin, never to another one a
    /// Link header names.
    fn may_send_to(&self, url: &str) -> bool {
        self.origin.is_some()
            && reqwest::Url::parse(url)
                .is_ok_and(|u| Some(u.origin().ascii_serialization()) == self.origin)
    }

    /// 403 and 429 come back as errors: rate limits as `RateLimited` (after
    /// one short `retry-after` wait), others as `Http`.
    async fn get(&self, url: &str) -> Result<reqwest::Response, GhError> {
        if !self.may_send_to(url) {
            let shown = reqwest::Url::parse(url)
                .map(|u| u.origin().ascii_serialization())
                .unwrap_or_else(|_| url.to_string());
            return Err(GhError::Refused(shown));
        }
        let mut retried = false;
        loop {
            let resp = self
                .http
                .get(url)
                .timeout(Duration::from_secs(30))
                .bearer_auth(&self.token)
                .header("Accept", "application/vnd.github+json")
                .header("X-GitHub-Api-Version", "2022-11-28")
                .header("User-Agent", "Edwin-desktop")
                .send()
                .await
                .map_err(|e| GhError::Network(e.to_string()))?;
            let status = resp.status().as_u16();
            if status == 401 {
                return Err(GhError::Unauthorized);
            }
            if status != 403 && status != 429 {
                return Ok(resp);
            }
            let h = resp.headers().clone();
            let retry_after = header(&h, "retry-after").and_then(|s| s.trim().parse::<u64>().ok());
            let body = resp.text().await.unwrap_or_default();
            let primary = header(&h, "x-ratelimit-remaining") == Some("0");
            let limited = status == 429
                || retry_after.is_some()
                || primary
                || body.to_ascii_lowercase().contains("secondary rate limit");
            if !limited {
                return Err(GhError::Http(status, body));
            }
            match retry_after {
                Some(secs) if !retried && secs <= MAX_RETRY_WAIT => {
                    retried = true;
                    tokio::time::sleep(Duration::from_secs(secs.max(1))).await;
                }
                None if primary => return Err(GhError::RateLimited(reset_time(&h))),
                // Secondary limits without retry-after: at least a minute.
                wait => {
                    let secs = wait.unwrap_or(MAX_RETRY_WAIT);
                    let at = Local::now() + chrono::Duration::seconds(secs as i64);
                    return Err(GhError::RateLimited(at.format("%H:%M").to_string()));
                }
            }
        }
    }

    pub async fn login(&self) -> Result<String, GhError> {
        let resp = self.get(&format!("{}/user", self.api)).await?;
        let status = resp.status();
        if !status.is_success() {
            return Err(GhError::Http(
                status.as_u16(),
                resp.text().await.unwrap_or_default(),
            ));
        }
        let u: User = resp
            .json()
            .await
            .map_err(|e| GhError::Network(e.to_string()))?;
        Ok(u.login)
    }

    /// Every repository the account can access (owned, collaborator, org).
    pub async fn repos(&self) -> Result<Vec<Repo>, GhError> {
        let mut url = Some(format!(
            "{}/user/repos?per_page=100&affiliation=owner,collaborator,organization_member&sort=pushed",
            self.api
        ));
        let mut all = Vec::new();
        while let Some(u) = url.take() {
            let resp = self.get(&u).await?;
            let status = resp.status();
            if !status.is_success() {
                return Err(GhError::Http(
                    status.as_u16(),
                    resp.text().await.unwrap_or_default(),
                ));
            }
            url = next_link(resp.headers());
            let page: Vec<Repo> = resp
                .json()
                .await
                .map_err(|e| GhError::Network(e.to_string()))?;
            all.extend(page);
        }
        Ok(all)
    }

    pub async fn failed_runs(
        &self,
        repo: &str,
        since: DateTime<Local>,
        until: Option<DateTime<Local>>,
    ) -> Result<RepoRuns, GhError> {
        let created = created_filter(since, until);
        let mut runs: Vec<Run> = Vec::new();
        let mut url = Some(
            reqwest::Url::parse_with_params(
                &format!("{}/repos/{repo}/actions/runs", self.api),
                &[
                    ("status", "completed"),
                    ("per_page", "100"),
                    ("exclude_pull_requests", "true"),
                    ("created", &created),
                ],
            )
            .map_err(|e| GhError::Network(e.to_string()))?
            .to_string(),
        );
        while let Some(u) = url.take() {
            let resp = match self.get(&u).await {
                Err(GhError::Http(403, body)) => {
                    return Ok(RepoRuns::Skipped(Some(api_message(&body))));
                }
                r => r?,
            };
            let status = resp.status().as_u16();
            if status == 404 || status == 409 {
                return Ok(RepoRuns::Skipped(None));
            }
            if !resp.status().is_success() {
                return Err(GhError::Http(status, resp.text().await.unwrap_or_default()));
            }
            url = next_link(resp.headers());
            let page: RunsPage = resp
                .json()
                .await
                .map_err(|e| GhError::Network(e.to_string()))?;
            for r in page.workflow_runs {
                let failed = r
                    .conclusion
                    .as_deref()
                    .is_some_and(|c| FAILED_CONCLUSIONS.contains(&c));
                if failed && !runs.iter().any(|x| x.id == r.id) {
                    runs.push(r);
                }
            }
        }
        Ok(RepoRuns::Runs(
            runs.into_iter()
                .map(|r| FailedRun {
                    repo: repo.to_string(),
                    workflow: r.name.unwrap_or_else(|| "(이름 없음)".into()),
                    title: r.display_title.unwrap_or_default(),
                    branch: r.head_branch,
                    event: r.event,
                    conclusion: r.conclusion.unwrap_or_else(|| "failure".into()),
                    run_number: r.run_number,
                    created_at: r.created_at.with_timezone(&Local),
                    url: r.html_url,
                })
                .collect(),
        ))
    }

    /// Failed runs across `repos`, a few requests at a time. `progress` gets
    /// (done, total) after each repository. A repository that fails is listed
    /// as skipped with the reason; a rate limit stops the rest, which come
    /// back unchecked; only a rejected sign-in is an error.
    pub async fn failed_runs_all(
        &self,
        repos: &[Repo],
        since: DateTime<Local>,
        until: Option<DateTime<Local>>,
        mut progress: impl FnMut(usize, usize),
    ) -> Result<FailedRuns, GhError> {
        let total = repos.len();
        let mut futs = Vec::with_capacity(total);
        for r in repos {
            let name = r.full_name.clone();
            futs.push(async move {
                let res = self.failed_runs(&name, since, until).await;
                (name, res)
            });
        }
        let mut stream = futures::stream::iter(futs).buffer_unordered(8);
        let mut out = FailedRuns::default();
        let mut done: Vec<String> = Vec::with_capacity(total);
        while let Some((name, res)) = stream.next().await {
            match res {
                Ok(RepoRuns::Runs(r)) => out.failures.extend(r),
                Ok(RepoRuns::Skipped(None)) => out.skipped.push(name.clone()),
                Ok(RepoRuns::Skipped(Some(why))) => {
                    let why: String = why.chars().take(120).collect();
                    out.skipped.push(format!("{name} ({why})"));
                }
                Err(GhError::RateLimited(at)) => {
                    out.limited = Some(at);
                    break;
                }
                Err(e @ GhError::Unauthorized) => return Err(e),
                Err(e) => {
                    let why: String = e.to_string().chars().take(120).collect();
                    out.skipped.push(format!("{name} ({why})"));
                }
            }
            done.push(name);
            progress(done.len(), total);
        }
        out.unchecked = repos
            .iter()
            .map(|r| r.full_name.clone())
            .filter(|n| !done.contains(n))
            .collect();
        out.failures
            .sort_by_key(|f| std::cmp::Reverse(f.created_at));
        out.skipped.sort();
        out.unchecked.sort();
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts() {
        assert_eq!(web_host("https://api.github.com"), "github.com");
        assert_eq!(
            web_host("https://github.corp.example/api/v3"),
            "github.corp.example"
        );
    }

    #[test]
    fn link_header() {
        let mut h = reqwest::header::HeaderMap::new();
        h.insert(
            "link",
            r#"<https://api.github.com/user/repos?page=2>; rel="next", <https://api.github.com/user/repos?page=5>; rel="last""#
                .parse()
                .unwrap(),
        );
        assert_eq!(
            next_link(&h).as_deref(),
            Some("https://api.github.com/user/repos?page=2")
        );
    }

    #[test]
    fn token_stays_on_the_api_origin() {
        let c = |api: &str| Client::new(reqwest::Client::new(), api, "t".into());
        let gh = c("https://api.github.com/");
        assert!(gh.may_send_to("https://api.github.com/user/repos?page=2"));
        assert!(!gh.may_send_to("https://evil.example/user/repos?page=2"));
        assert!(!gh.may_send_to("http://api.github.com/user"));
        assert!(
            !c("http://ghe.corp.example/api/v3").may_send_to("http://ghe.corp.example/api/v3/user")
        );
        assert!(c("http://localhost:8080").may_send_to("http://localhost:8080/user"));
        assert_eq!(
            token_origin("https://ghe.corp.example/api/v3/").as_deref(),
            Some("https://ghe.corp.example")
        );
        assert_eq!(token_origin("http://8.8.8.8/api/v3"), None);
        assert_eq!(token_origin("ftp://ghe.corp"), None);
    }

    #[test]
    fn created_range_excludes_the_end() {
        use chrono::TimeZone;
        let since = Utc
            .with_ymd_and_hms(2026, 12, 7, 0, 0, 0)
            .unwrap()
            .with_timezone(&Local);
        let until = Utc
            .with_ymd_and_hms(2026, 12, 14, 0, 0, 0)
            .unwrap()
            .with_timezone(&Local);
        assert_eq!(
            created_filter(since, Some(until)),
            "2026-12-07T00:00:00Z..2026-12-13T23:59:59Z"
        );
        assert_eq!(created_filter(since, None), ">=2026-12-07T00:00:00Z");
    }

    #[tokio::test]
    async fn rate_limit_keeps_what_was_found() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]).to_string();
                    let path = req.split_whitespace().nth(1).unwrap_or("").to_string();
                    assert!(
                        path.contains("status=completed") && path.contains("created="),
                        "{path}"
                    );
                    let runs = r#"{"workflow_runs":[
                        {"id":1,"name":"CI","head_branch":"main","event":"push","conclusion":"failure","run_number":1,"created_at":"2026-12-08T01:02:03Z","html_url":"u1"},
                        {"id":2,"name":"CI","head_branch":"main","event":"push","conclusion":"success","run_number":2,"created_at":"2026-12-08T02:02:03Z","html_url":"u2"},
                        {"id":3,"name":"CI","head_branch":"main","event":"push","conclusion":"timed_out","run_number":3,"created_at":"2026-12-08T03:02:03Z","html_url":"u3"}]}"#;
                    let resp = if path.starts_with("/repos/me/ok/") {
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{runs}",
                            runs.len()
                        )
                    } else if path.starts_with("/repos/me/link/") {
                        format!(
                            "HTTP/1.1 200 OK\r\nLink: <http://evil.invalid/next>; rel=\"next\"\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{runs}",
                            runs.len()
                        )
                    } else {
                        let wait = if path.starts_with("/repos/me/limited/") {
                            300
                        } else {
                            3000
                        };
                        tokio::time::sleep(Duration::from_millis(wait)).await;
                        "HTTP/1.1 403 Forbidden\r\nx-ratelimit-remaining: 0\r\nx-ratelimit-reset: 1700000000\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".to_string()
                    };
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });
        let client = Client::new(
            reqwest::Client::new(),
            &format!("http://{addr}"),
            "t".into(),
        );
        let repos: Vec<Repo> = ["me/ok", "me/link", "me/limited", "me/late"]
            .iter()
            .map(|n| Repo {
                full_name: n.to_string(),
                archived: false,
                disabled: false,
            })
            .collect();
        let found = client
            .failed_runs_all(
                &repos,
                Local::now() - chrono::Duration::days(7),
                None,
                |_, _| {},
            )
            .await
            .unwrap();
        let mut numbers: Vec<u64> = found.failures.iter().map(|f| f.run_number).collect();
        numbers.sort();
        assert_eq!(numbers, [1, 3]);
        assert_eq!(found.skipped.len(), 1);
        assert!(
            found.skipped[0].starts_with("me/link (http://evil.invalid"),
            "{:?}",
            found.skipped
        );
        assert_eq!(found.unchecked, ["me/late", "me/limited"]);
        assert!(found.limited.is_some());
    }

    #[test]
    fn error_messages() {
        assert_eq!(
            api_message(
                r#"{"message":"Resource protected by organization SAML enforcement.","documentation_url":"x"}"#
            ),
            "Resource protected by organization SAML enforcement."
        );
        assert_eq!(api_message(" Forbidden \n"), "Forbidden");
    }

    #[test]
    fn parses_runs() {
        let page: RunsPage = serde_json::from_str(
            r#"{"total_count":1,"workflow_runs":[{"id":1,"name":"CI","display_title":"Fix build","head_branch":"main",
            "event":"push","status":"completed","conclusion":"failure","run_number":42,
            "created_at":"2026-12-08T01:02:03Z","html_url":"https://github.com/me/x/actions/runs/1"}]}"#,
        )
        .unwrap();
        assert_eq!(page.workflow_runs[0].run_number, 42);
    }
}
