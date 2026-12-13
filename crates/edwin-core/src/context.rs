//! Shared services for jobs: HTTP client, settings, secrets, PATH, logs.

use crate::browser::BrowserManager;
use crate::llm::LlmConfig;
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
    /// Personal skills, one folder each.
    pub skills_dir: Option<PathBuf>,
    /// Guided tours (`*.json`) from before skills; loaded as guide skills.
    pub guides_dir: Option<PathBuf>,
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
            skills_dir: None,
            guides_dir: None,
        }
    }

    pub fn with_guides_dir(mut self, dir: PathBuf) -> Self {
        self.guides_dir = Some(dir);
        self
    }

    pub fn with_skills_dir(mut self, dir: PathBuf) -> Self {
        self.skills_dir = Some(dir);
        self
    }

    /// Every skill that loads, and the errors of those that do not.
    pub fn skill_catalog(&self) -> (Vec<crate::skill::Skill>, Vec<String>) {
        let s = self.settings();
        let team: Vec<PathBuf> = s
            .skill_dirs
            .iter()
            .map(|d| d.trim())
            .filter(|d| !d.is_empty())
            .map(PathBuf::from)
            .collect();
        crate::skill::catalog(&crate::skill::Dirs {
            team: &team,
            legacy_guides: self.guides_dir.as_deref(),
            user: self.skills_dir.as_deref(),
            disabled: &s.disabled_skills,
        })
    }

    pub fn skills(&self) -> Vec<crate::skill::Skill> {
        self.skill_catalog().0
    }

    pub fn skill(&self, name: &str) -> Option<crate::skill::Skill> {
        self.skills().into_iter().find(|s| s.name == name)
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

    /// The API key: stored in Edwin, else OPENAI_API_KEY.
    pub fn llm_key(&self) -> Option<String> {
        self.secrets
            .get(Secret::LlmApiKey)
            .or_else(|| std::env::var("OPENAI_API_KEY").ok())
            .filter(|k| !k.trim().is_empty())
    }

    /// The LLM settings resolved for a call. Err explains what is missing.
    /// Empty settings fall back to OPENAI_BASE_URL (else OpenAI) and EDWIN_LLM_MODEL.
    pub fn llm(&self) -> Result<LlmConfig, String> {
        let cfg = self.llm_connection(&self.settings().llm)?;
        if cfg.model.is_empty() {
            return Err("LLM 모델이 설정되지 않았습니다".into());
        }
        Ok(cfg)
    }

    /// `s` resolved like `llm`, but the model may be empty (to list models
    /// before one is chosen).
    pub fn llm_connection(&self, s: &crate::settings::LlmSettings) -> Result<LlmConfig, String> {
        let env = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        let base_url = Some(s.base_url.trim().to_string())
            .filter(|v| !v.is_empty())
            .or_else(|| env("OPENAI_BASE_URL"))
            .unwrap_or_else(|| "https://api.openai.com/v1".into());
        let model = Some(s.model.trim().to_string())
            .filter(|v| !v.is_empty())
            .or_else(|| env("EDWIN_LLM_MODEL"))
            .unwrap_or_default();
        let headers = crate::llm::parse_headers(&s.headers)
            .map_err(|e| format!("추가 헤더 설정 오류: {e}"))?;
        let cfg = LlmConfig {
            base_url,
            model,
            api_key: self.llm_key(),
            key_header: s.api_key_header.clone(),
            headers,
            vision: s.vision,
        };
        cfg.endpoint()?;
        Ok(cfg)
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
