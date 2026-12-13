//! Shared services for jobs: HTTP client, settings, secrets, PATH, logs.

use crate::browser::BrowserManager;
use crate::llm::LlmConfig;
use crate::settings::{LlmSettings, Secret, SecretStore, Settings};
use crate::shell::{self, ShellEnv};
use regex::Regex;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, RwLock};
use tokio_util::sync::CancellationToken;

const OPENAI_BASE: &str = "https://api.openai.com/v1";

static GH_HOST: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9.-]*(:\d+)?$").unwrap());

fn env(k: &str) -> Option<String> {
    std::env::var(k).ok().filter(|v| !v.trim().is_empty())
}

/// The base URL `s` resolves to, and whether it came from OPENAI_BASE_URL.
fn resolve_base(s: &LlmSettings) -> (String, bool) {
    match Some(s.base_url.trim().to_string()).filter(|v| !v.is_empty()) {
        Some(b) => (b, false),
        None => match env("OPENAI_BASE_URL") {
            Some(b) => (b.trim().to_string(), true),
            None => (OPENAI_BASE.into(), false),
        },
    }
}

fn origin(url: &str) -> Option<String> {
    reqwest::Url::parse(url.trim())
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https"))
        .map(|u| u.origin().ascii_serialization())
}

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
            http: reqwest::Client::builder()
                .redirect(crate::llm::redirect_policy())
                .build()
                .expect("HTTP client"),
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

    /// Save `s`. The origin the API key is bound to is kept as it is; only
    /// [`Self::set_llm_key`] changes it.
    pub fn save_settings(&self, mut s: Settings) -> std::io::Result<()> {
        s.llm.key_origin = self.settings().llm.key_origin;
        self.write_settings(s)
    }

    fn write_settings(&self, s: Settings) -> std::io::Result<()> {
        if let Some(p) = &self.settings_path {
            s.save(p)?;
        }
        *self.settings.write().unwrap() = s;
        Ok(())
    }

    /// Store the LLM API key (None or blank deletes it) and bind it to the
    /// origin of the saved base URL: it is never sent to another origin.
    pub fn set_llm_key(&self, key: Option<&str>) -> Result<(), String> {
        let mut s = self.settings();
        match key.map(str::trim).filter(|k| !k.is_empty()) {
            Some(k) => {
                let bound = origin(&resolve_base(&s.llm).0)
                    .ok_or("LLM API 주소가 올바르지 않아 키를 저장할 수 없습니다")?;
                self.secrets
                    .set(Secret::LlmApiKey, k)
                    .map_err(|e| e.to_string())?;
                s.llm.key_origin = bound;
            }
            None => {
                self.secrets
                    .delete(Secret::LlmApiKey)
                    .map_err(|e| e.to_string())?;
                s.llm.key_origin.clear();
            }
        }
        self.write_settings(s)
            .map_err(|e| format!("설정을 저장할 수 없습니다: {e}"))
    }

    /// The key to send to `url`: the stored key when `url` has the origin it
    /// is bound to, else OPENAI_API_KEY for OpenAI itself or an
    /// OPENAI_BASE_URL server. Never over plain http to another machine.
    fn llm_key_for(&self, url: &reqwest::Url, base_from_env: bool) -> Option<String> {
        if !crate::llm::may_carry_key(url) {
            return None;
        }
        let here = url.origin().ascii_serialization();
        let saved = self.settings().llm;
        let bound = Some(saved.key_origin.clone())
            .filter(|o| !o.is_empty())
            .or_else(|| origin(&resolve_base(&saved).0));
        let stored = self
            .secrets
            .get(Secret::LlmApiKey)
            .filter(|k| !k.trim().is_empty())
            .filter(|_| bound.as_deref() == Some(here.as_str()));
        stored.or_else(|| {
            let openai = Some(here.as_str()) == origin(OPENAI_BASE).as_deref();
            (openai || base_from_env)
                .then(|| env("OPENAI_API_KEY"))
                .flatten()
        })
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
    /// The stored key goes only to the origin it was saved for (see
    /// [`Self::set_llm_key`]), so `s` may hold an unsaved, untrusted URL.
    pub fn llm_connection(&self, s: &LlmSettings) -> Result<LlmConfig, String> {
        let (base_url, base_from_env) = resolve_base(s);
        let model = Some(s.model.trim().to_string())
            .filter(|v| !v.is_empty())
            .or_else(|| env("EDWIN_LLM_MODEL"))
            .unwrap_or_default();
        let headers = crate::llm::parse_headers(&s.headers)
            .map_err(|e| format!("추가 헤더 설정 오류: {e}"))?;
        let mut cfg = LlmConfig {
            base_url,
            model,
            api_key: None,
            key_header: s.api_key_header.clone(),
            headers,
            vision: s.vision,
        };
        let url = cfg.endpoint()?;
        cfg.api_key = self.llm_key_for(&url, base_from_env);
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
        if !GH_HOST.is_match(&host) {
            return None;
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::MemoryStore;

    fn ctx(base_url: &str) -> Context {
        let mut s = Settings::default();
        s.llm.base_url = base_url.into();
        s.llm.model = "m".into();
        Context::new(
            s,
            None,
            Arc::new(MemoryStore::default()),
            std::env::temp_dir(),
        )
    }

    fn key_for(c: &Context, base_url: &str) -> Option<String> {
        let s = LlmSettings {
            base_url: base_url.into(),
            ..c.settings().llm
        };
        c.llm_connection(&s).unwrap().api_key
    }

    #[test]
    fn stored_key_stays_with_its_origin() {
        let c = ctx("https://gw.corp.example/v1");
        c.set_llm_key(Some(" sk-1 ")).unwrap();
        assert_eq!(c.settings().llm.key_origin, "https://gw.corp.example");
        assert_eq!(c.llm().unwrap().api_key.as_deref(), Some("sk-1"));
        assert_eq!(
            key_for(&c, "https://gw.corp.example:443/other/v1").as_deref(),
            Some("sk-1")
        );
        assert_eq!(key_for(&c, "https://evil.example/v1"), None);
        assert_eq!(key_for(&c, "http://gw.corp.example/v1"), None);
        // Saving other settings does not move the binding.
        let mut s = c.settings();
        s.llm.base_url = "https://evil.example/v1".into();
        s.llm.key_origin = "https://evil.example".into();
        c.save_settings(s).unwrap();
        assert_eq!(c.settings().llm.key_origin, "https://gw.corp.example");
        assert_eq!(c.llm().unwrap().api_key, None);
        c.set_llm_key(None).unwrap();
        assert_eq!(c.settings().llm.key_origin, "");
    }

    #[test]
    fn no_keys_over_plain_http_to_other_machines() {
        let c = ctx("http://10.0.0.5:8000/v1");
        c.secrets.set(Secret::LlmApiKey, "sk-2").unwrap();
        assert_eq!(c.llm().unwrap().api_key, None);
        let local = ctx("http://localhost:11434/v1");
        local.set_llm_key(Some("sk-3")).unwrap();
        assert_eq!(local.llm().unwrap().api_key.as_deref(), Some("sk-3"));
    }

    #[test]
    fn gh_hosts() {
        assert!(GH_HOST.is_match("github.com"));
        assert!(GH_HOST.is_match("ghe.corp:8443"));
        assert!(!GH_HOST.is_match("x & calc"));
        assert!(!GH_HOST.is_match("-x"));
        assert!(!GH_HOST.is_match("a;b"));
    }
}
