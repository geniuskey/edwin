//! Shared services for jobs: HTTP client, settings, secrets, PATH, logs.

use crate::browser::BrowserManager;
use crate::settings::{Secret, SecretStore, Settings};
use crate::shell::{self, ShellEnv};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use tokio_util::sync::CancellationToken;

pub struct Context {
    pub http: reqwest::Client,
    pub settings: RwLock<Settings>,
    pub settings_path: Option<PathBuf>,
    pub secrets: Arc<dyn SecretStore>,
    pub shell: ShellEnv,
    pub log_dir: PathBuf,
    /// Edwin's own browser, shared by web tasks (one at a time).
    pub browser: BrowserManager,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TokenSource {
    /// Pasted into Edwin's settings, kept in the OS credential store.
    Stored,
    /// GITHUB_TOKEN or GH_TOKEN.
    Environment,
    /// `gh auth token` from the GitHub CLI.
    GhCli,
}

impl TokenSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::Stored => "Edwin에 저장한 토큰",
            Self::Environment => "환경 변수 GITHUB_TOKEN",
            Self::GhCli => "GitHub CLI(gh) 로그인",
        }
    }
}

impl Context {
    pub fn new(
        settings: Settings,
        settings_path: Option<PathBuf>,
        secrets: Arc<dyn SecretStore>,
        log_dir: PathBuf,
    ) -> Self {
        Self {
            http: reqwest::Client::builder().build().expect("HTTP client"),
            settings: RwLock::new(settings),
            settings_path,
            secrets,
            shell: ShellEnv::new(),
            log_dir,
            browser: BrowserManager::new(default_browser_profile()),
        }
    }

    /// Keep the browser profile (sign-ins, cookies) in `dir`.
    pub fn with_browser_profile(mut self, dir: PathBuf) -> Self {
        self.browser = BrowserManager::new(dir);
        self
    }

    pub fn settings(&self) -> Settings {
        self.settings.read().unwrap().clone()
    }

    pub fn save_settings(&self, s: Settings) -> std::io::Result<()> {
        if let Some(p) = &self.settings_path {
            s.save(p)?;
        }
        *self.settings.write().unwrap() = s;
        Ok(())
    }

    pub fn anthropic_key(&self) -> Option<String> {
        self.secrets
            .get(Secret::AnthropicKey)
            .or_else(|| std::env::var("ANTHROPIC_API_KEY").ok())
            .filter(|k| !k.trim().is_empty())
    }

    /// The token to use for GitHub, in order: stored in Edwin, environment,
    /// GitHub CLI.
    pub async fn github_token(&self, cancel: &CancellationToken) -> Option<(String, TokenSource)> {
        if let Some(t) = self
            .secrets
            .get(Secret::GitHubToken)
            .filter(|t| !t.trim().is_empty())
        {
            return Some((t, TokenSource::Stored));
        }
        for var in ["GITHUB_TOKEN", "GH_TOKEN"] {
            if let Ok(t) = std::env::var(var)
                && !t.trim().is_empty()
            {
                return Some((t, TokenSource::Environment));
            }
        }
        let host = crate::github::web_host(&self.settings().github_api);
        self.shell.refresh().await;
        let out = shell::capture(
            &format!("gh auth token --hostname {host}"),
            None,
            &self.shell,
            cancel,
        )
        .await
        .ok()??;
        let token = out.lines().last()?.trim().to_string();
        (!token.is_empty()).then_some((token, TokenSource::GhCli))
    }

    pub fn github(&self, token: String) -> crate::github::Client {
        crate::github::Client::new(self.http.clone(), &self.settings().github_api, token)
    }
}

fn default_browser_profile() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("Edwin")
        .join("browser-profile")
}
