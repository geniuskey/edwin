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
}

#[derive(Debug, Clone)]
pub struct Client {
    http: reqwest::Client,
    api: String,
    token: String,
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
    /// Actions disabled or the token may not read them.
    Skipped,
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
            api: api.trim_end_matches('/').to_string(),
            token,
        }
    }

    async fn get(&self, url: &str) -> Result<reqwest::Response, GhError> {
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
        let remaining = resp
            .headers()
            .get("x-ratelimit-remaining")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        if (status == 403 || status == 429) && remaining.as_deref() == Some("0") {
            let reset = resp
                .headers()
                .get("x-ratelimit-reset")
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.parse::<i64>().ok())
                .and_then(|t| DateTime::from_timestamp(t, 0))
                .map(|t| t.with_timezone(&Local).format("%H:%M").to_string())
                .unwrap_or_else(|| "잠시".into());
            return Err(GhError::RateLimited(reset));
        }
        Ok(resp)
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
        let fmt = |t: DateTime<Local>| {
            t.with_timezone(&Utc)
                .to_rfc3339_opts(SecondsFormat::Secs, true)
        };
        let created = match until {
            Some(u) => format!("{}..{}", fmt(since), fmt(u)),
            None => format!(">={}", fmt(since)),
        };
        let mut url = Some(
            reqwest::Url::parse_with_params(
                &format!("{}/repos/{repo}/actions/runs", self.api),
                &[
                    ("status", "failure"),
                    ("per_page", "100"),
                    ("exclude_pull_requests", "true"),
                    ("created", &created),
                ],
            )
            .map_err(|e| GhError::Network(e.to_string()))?
            .to_string(),
        );
        let mut runs = Vec::new();
        while let Some(u) = url.take() {
            let resp = self.get(&u).await?;
            let status = resp.status().as_u16();
            if status == 403 || status == 404 || status == 409 {
                return Ok(RepoRuns::Skipped);
            }
            if !resp.status().is_success() {
                return Err(GhError::Http(status, resp.text().await.unwrap_or_default()));
            }
            url = next_link(resp.headers());
            let page: RunsPage = resp
                .json()
                .await
                .map_err(|e| GhError::Network(e.to_string()))?;
            runs.extend(page.workflow_runs.into_iter().map(|r| FailedRun {
                repo: repo.to_string(),
                workflow: r.name.unwrap_or_else(|| "(이름 없음)".into()),
                title: r.display_title.unwrap_or_default(),
                branch: r.head_branch,
                event: r.event,
                conclusion: r.conclusion.unwrap_or_else(|| "failure".into()),
                run_number: r.run_number,
                created_at: r.created_at.with_timezone(&Local),
                url: r.html_url,
            }));
        }
        Ok(RepoRuns::Runs(runs))
    }

    /// Failed runs across `repos`, a few requests at a time. `progress` gets
    /// (done, total) after each repository.
    pub async fn failed_runs_all(
        &self,
        repos: &[Repo],
        since: DateTime<Local>,
        until: Option<DateTime<Local>>,
        mut progress: impl FnMut(usize, usize),
    ) -> Result<(Vec<FailedRun>, Vec<String>), GhError> {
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
        let (mut failures, mut skipped, mut done) = (Vec::new(), Vec::new(), 0);
        while let Some((name, res)) = stream.next().await {
            done += 1;
            match res? {
                RepoRuns::Runs(r) => failures.extend(r),
                RepoRuns::Skipped => skipped.push(name),
            }
            progress(done, total);
        }
        failures.sort_by_key(|f| std::cmp::Reverse(f.created_at));
        skipped.sort();
        Ok((failures, skipped))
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
