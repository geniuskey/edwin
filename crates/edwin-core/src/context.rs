//! Shared services for jobs: HTTP client, settings, secrets, PATH, logs.

use crate::browser::BrowserManager;
use crate::edition::{Bundle, Edition, Feature};
use crate::llm::LlmConfig;
use crate::settings::{LlmSettings, Secret, SecretStore, Settings};
use crate::shell::{self, ShellEnv};
use regex::Regex;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, PoisonError, RwLock};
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

/// See [`Context::llm_key_binding`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyBinding {
    /// "https://host:port"; empty when the key is not bound yet.
    pub origin: String,
    pub sent_to_base: bool,
}

pub struct Context {
    edition: Option<Edition>,
    preview: bool,
    packaged: Vec<crate::skill::Skill>,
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
            edition: None,
            preview: false,
            packaged: vec![],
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

    pub fn with_bundle(mut self, bundle: Bundle) -> anyhow::Result<Self> {
        let (edition, skills) = bundle.load()?;
        if !edition.policy.allow_personal_skills {
            self.skills_dir = None;
            self.guides_dir = None;
        }
        self.packaged = skills;
        self.edition = Some(edition);
        Ok(self)
    }

    /// A fresh employee session. Never read the operator's saved settings,
    /// credential manager, GitHub CLI login or personal skill folders.
    pub fn employee_preview(bundle: Bundle, dir: &std::path::Path) -> anyhow::Result<Self> {
        let mut ctx = Self::new(
            Settings::default(),
            None,
            Arc::new(crate::settings::MemoryStore::default()),
            dir.join("jobs"),
        )
        .with_browser_profile(dir.join("browser-profile"))
        .with_skills_dir(dir.join("skills"))
        .with_guides_dir(dir.join("guides"))
        .with_bundle(bundle)?;
        ctx.preview = true;
        Ok(ctx)
    }

    pub fn is_preview(&self) -> bool {
        self.preview
    }

    pub fn edition(&self) -> Option<&Edition> {
        self.edition.as_ref()
    }

    pub fn enabled(&self, feature: Feature) -> bool {
        self.edition().is_none_or(|e| e.enabled(feature))
    }

    pub fn require(&self, feature: Feature) -> Result<(), String> {
        if self.enabled(feature) {
            Ok(())
        } else {
            Err("이 배포판에서 사용할 수 없는 기능입니다".into())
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
        if let Some(e) = self.edition() {
            let mut skills = self.packaged.clone();
            let mut errors = vec![];
            if e.policy.allow_personal_skills {
                let (extra, issues) = crate::skill::catalog_from(
                    &crate::skill::Dirs {
                        legacy_guides: self.guides_dir.as_deref(),
                        user: self.skills_dir.as_deref(),
                        ..Default::default()
                    },
                    false,
                );
                errors = issues;
                for mut s in extra {
                    if skills.iter().any(|x| x.name == s.name) || !e.permit_skill(&mut s) {
                        errors.push(format!(
                            "{}: 조직 스킬과 중복되거나 배포판에서 허용되지 않습니다",
                            s.name
                        ));
                    } else {
                        skills.push(s);
                    }
                }
            }
            return (skills, errors);
        }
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
        let mut s = self
            .settings
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(e) = self.edition() {
            e.apply(&mut s);
        }
        s
    }

    /// Save `s`. The origin the API key is bound to is kept as it is; only
    /// [`Self::set_llm_key`] changes it. A stored key not yet bound is first
    /// bound to the previously saved base URL, so the new one does not take it.
    pub fn save_settings(&self, mut s: Settings) -> std::io::Result<()> {
        if let Some(e) = self.edition() {
            e.apply(&mut s);
        }
        let previous = self.settings();
        s.github_token_origin = previous.github_token_origin;
        let previous = previous.llm;
        s.llm.key_origin = previous.key_origin.clone();
        if s.llm.key_origin.is_empty()
            && self.stored_llm_key().is_some()
            && !previous.base_url.trim().is_empty()
            && let Some(o) = origin(&previous.base_url)
        {
            s.llm.key_origin = o;
        }
        self.write_settings(s)
    }

    fn write_settings(&self, s: Settings) -> std::io::Result<()> {
        if let Some(p) = &self.settings_path {
            s.save(p)?;
        }
        *self
            .settings
            .write()
            .unwrap_or_else(PoisonError::into_inner) = s;
        Ok(())
    }

    fn stored_llm_key(&self) -> Option<String> {
        self.secrets
            .get(Secret::LlmApiKey)
            .filter(|k| !k.trim().is_empty())
    }

    fn stored_github_token(&self) -> Option<String> {
        self.secrets
            .get(Secret::GitHubToken)
            .filter(|t| !t.trim().is_empty())
    }

    /// Bind a stored LLM API key or GitHub token saved before they had an
    /// origin to the saved base URL. Call once at startup, and only when the
    /// settings file was read cleanly: defaults from a missing or corrupt
    /// file must not decide where a secret goes. Until then such an LLM key
    /// is never sent, and such a GitHub token only to api.github.com.
    pub fn migrate_key_origin(&self) -> std::io::Result<()> {
        let mut s = self.settings();
        let mut changed = false;
        if s.llm.key_origin.is_empty()
            && self.stored_llm_key().is_some()
            && let Some(o) = origin(&resolve_base(&s.llm).0)
        {
            s.llm.key_origin = o;
            changed = true;
        }
        if s.github_token_origin.is_empty()
            && self.stored_github_token().is_some()
            && let Some(o) = crate::github::token_origin(&s.github_api)
        {
            s.github_token_origin = o;
            changed = true;
        }
        if changed {
            self.write_settings(s)
        } else {
            Ok(())
        }
    }

    /// Store the GitHub token (None or blank deletes it) and bind it to the
    /// origin of the saved GitHub API URL. Err when that URL is plain http
    /// on the public internet.
    pub fn set_github_token(&self, token: Option<&str>) -> Result<(), String> {
        let mut s = self.settings();
        match token.map(str::trim).filter(|t| !t.is_empty()) {
            Some(t) => {
                let bound = crate::github::token_origin(&s.github_api).ok_or_else(|| {
                    format!(
                        "GitHub API 주소({})가 https가 아니어서 토큰을 보낼 수 없습니다",
                        s.github_api.trim()
                    )
                })?;
                self.secrets
                    .set(Secret::GitHubToken, t)
                    .map_err(|e| format!("토큰을 저장할 수 없습니다: {e}"))?;
                s.github_token_origin = bound;
            }
            None => {
                self.secrets
                    .delete(Secret::GitHubToken)
                    .map_err(|e| e.to_string())?;
                s.github_token_origin.clear();
            }
        }
        self.write_settings(s)
            .map_err(|e| format!("설정을 저장할 수 없습니다: {e}"))
    }

    /// Store the LLM API key (None or blank deletes it) and bind it to the
    /// origin of `base_url` (resolved like the saved one; None: the saved
    /// base URL). The key is never sent to another origin. Err when the
    /// origin is plain http on the public internet.
    pub fn set_llm_key(&self, key: Option<&str>, base_url: Option<&str>) -> Result<(), String> {
        let mut s = self.settings();
        match key.map(str::trim).filter(|k| !k.is_empty()) {
            Some(k) => {
                let target = LlmSettings {
                    base_url: base_url.unwrap_or(&s.llm.base_url).to_string(),
                    ..s.llm.clone()
                };
                if let Some(e) = self.edition() {
                    e.check_endpoint(&target.base_url)?;
                }
                let base = resolve_base(&target).0;
                let bound =
                    origin(&base).ok_or("LLM API 주소가 올바르지 않아 키를 저장할 수 없습니다")?;
                let url = reqwest::Url::parse(base.trim()).map_err(|e| e.to_string())?;
                if !crate::llm::may_carry_key(&url) {
                    return Err(format!(
                        "{bound}은(는) 암호화되지 않은 http 주소라 키를 보낼 수 없습니다. \
                         https 주소를 쓰거나, 이 PC·사내망(사설 IP, .local, 점 없는 호스트 이름) 서버만 http로 쓸 수 있습니다"
                    ));
                }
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

    /// Where the stored API key is bound, and whether it would be sent to
    /// `base_url` (resolved like the saved one; None: the saved base URL).
    /// None when no key is stored.
    pub fn llm_key_binding(&self, base_url: Option<&str>) -> Option<KeyBinding> {
        self.stored_llm_key()?;
        let saved = self.settings().llm;
        let target = LlmSettings {
            base_url: base_url.unwrap_or(&saved.base_url).to_string(),
            ..saved.clone()
        };
        let base = resolve_base(&target).0;
        let sent_to_base = reqwest::Url::parse(base.trim()).is_ok_and(|u| {
            crate::llm::may_carry_key(&u)
                && origin(&base).as_deref() == Some(saved.key_origin.as_str())
        });
        Some(KeyBinding {
            origin: saved.key_origin,
            sent_to_base,
        })
    }

    /// The key to send to `url` and whether `url` may get `${ENV}` header
    /// values: the stored key when `url` has the origin it is bound to, else
    /// OPENAI_API_KEY for OpenAI itself or an OPENAI_BASE_URL server. Header
    /// values go where the key may, or to the saved base URL when no key is
    /// bound. Never over plain http off the local network.
    fn llm_key_for(&self, url: &reqwest::Url, base_from_env: bool) -> (Option<String>, bool) {
        if !crate::llm::may_carry_key(url) {
            return (None, false);
        }
        let here = url.origin().ascii_serialization();
        let saved = self.settings().llm;
        let bound = saved.key_origin.as_str();
        let bound_here = !bound.is_empty() && bound == here;
        let saved_here =
            bound.is_empty() && origin(&resolve_base(&saved).0).as_deref() == Some(here.as_str());
        let stored = self.stored_llm_key().filter(|_| bound_here);
        let openai = Some(here.as_str()) == origin(OPENAI_BASE).as_deref();
        let key = stored.or_else(|| {
            (self.edition.is_none() && (openai || base_from_env))
                .then(|| env("OPENAI_API_KEY"))
                .flatten()
        });
        (key, bound_here || saved_here || base_from_env)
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
        if let Some(e) = self.edition() {
            e.check_endpoint(&s.base_url)?;
        }
        let (base_url, base_from_env) = resolve_base(s);
        let model = Some(s.model.trim().to_string())
            .filter(|v| !v.is_empty())
            .or_else(|| {
                self.edition
                    .is_none()
                    .then(|| env("EDWIN_LLM_MODEL"))
                    .flatten()
            })
            .unwrap_or_default();
        let headers = crate::llm::parse_headers(&s.headers)
            .map_err(|e| format!("추가 헤더 설정 오류: {e}"))?;
        let mut cfg = LlmConfig {
            base_url,
            model,
            api_key: None,
            key_header: s.api_key_header.clone(),
            headers,
            vision: s.vision && self.edition().is_none_or(|e| e.policy.allow_screenshots),
        };
        let url = cfg.endpoint()?;
        let (key, trusted) = self.llm_key_for(&url, base_from_env);
        cfg.api_key = key;
        cfg.headers = crate::llm::resolve_headers(&cfg.headers, trusted && !self.preview);
        Ok(cfg)
    }

    /// The token to use for GitHub, in order: stored in Edwin (only for the
    /// origin it was saved for), environment (only for github.com), GitHub
    /// CLI. None when the API URL may not carry a token.
    pub async fn github_token(&self, cancel: &CancellationToken) -> Option<(String, TokenSource)> {
        self.require(Feature::Github).ok()?;
        let s = self.settings();
        let here = crate::github::token_origin(&s.github_api)?;
        let bound = Some(s.github_token_origin.as_str())
            .filter(|o| !o.is_empty())
            .unwrap_or(crate::github::DEFAULT_API);
        if let Some(t) = self.stored_github_token()
            && bound == here
        {
            return Some((t, TokenSource::Stored));
        }
        if self.preview {
            return None;
        }
        if here == crate::github::DEFAULT_API {
            for var in ["GITHUB_TOKEN", "GH_TOKEN"] {
                if let Ok(t) = std::env::var(var)
                    && !t.trim().is_empty()
                {
                    return Some((t, TokenSource::Environment));
                }
            }
        }
        let host = crate::github::web_host(&s.github_api);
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

    #[tokio::test]
    async fn employee_preview_is_ephemeral_and_uses_only_explicit_credentials() {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let make_session = || {
            let mut edition = Edition::default();
            edition.features.insert(Feature::Github, true);
            edition.policy.allow_personal_skills = true;
            edition.llm = Some(crate::edition::Gateway {
                base_url: "https://gateway.example/v1".into(),
                model: "org".into(),
            });
            Context::employee_preview(
                Bundle {
                    edition,
                    skills: vec![],
                },
                &root,
            )
            .unwrap()
        };
        let session = make_session();
        assert!(session.is_preview());
        assert_eq!(session.browser.profile, root.join("browser-profile"));
        assert_eq!(session.skills_dir, Some(root.join("skills")));
        assert_eq!(session.guides_dir, Some(root.join("guides")));
        assert_eq!(session.log_dir, root.join("jobs"));
        assert!(session.settings_path.is_none());
        let mut settings = session.settings();
        settings.hide_on_blur = false;
        settings.llm.headers = "X-Local: ${PATH}\nX-Team: demo".into();
        session.save_settings(settings).unwrap();
        session.set_llm_key(Some("preview-key"), None).unwrap();
        let llm = session.llm().unwrap();
        assert_eq!(llm.api_key.as_deref(), Some("preview-key"));
        assert_eq!(llm.headers, vec![("X-Team".into(), "demo".into())]);
        let cancel = CancellationToken::new();
        session
            .secrets
            .set(Secret::GitHubToken, "preview-token")
            .unwrap();
        assert_eq!(
            session.github_token(&cancel).await.unwrap().0,
            "preview-token"
        );
        let next = make_session();
        assert!(next.github_token(&cancel).await.is_none());
        assert!(next.llm().unwrap().api_key.is_none());
        assert!(next.settings().hide_on_blur);
        assert!(!root.join("settings.json").exists());
    }

    #[test]
    fn stored_key_stays_with_its_origin() {
        let c = ctx("https://gw.corp.example/v1");
        c.set_llm_key(Some(" sk-1 "), None).unwrap();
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
        c.set_llm_key(None, None).unwrap();
        assert_eq!(c.settings().llm.key_origin, "");
    }

    #[test]
    fn keys_over_plain_http_only_on_the_local_network() {
        for base in [
            "http://10.0.0.5:8000/v1",
            "http://192.168.1.2/v1",
            "http://gpu-srv:11434/v1",
            "http://box.local/v1",
            "http://localhost:11434/v1",
            "http://[::1]:8000/v1",
        ] {
            let c = ctx(base);
            c.set_llm_key(Some("sk-3"), None).unwrap();
            assert_eq!(c.llm().unwrap().api_key.as_deref(), Some("sk-3"), "{base}");
        }
        let c = ctx("http://llm.example.com/v1");
        assert!(c.set_llm_key(Some("sk-4"), None).is_err());
        assert_eq!(c.secrets.get(Secret::LlmApiKey), None);
        assert!(
            c.set_llm_key(Some("sk-4"), Some("http://8.8.8.8/v1"))
                .is_err()
        );
    }

    #[test]
    fn key_binds_to_the_given_base_url() {
        let c = ctx("https://old.example/v1");
        c.set_llm_key(Some("sk-5"), Some("https://new.example/v1"))
            .unwrap();
        assert_eq!(c.settings().llm.key_origin, "https://new.example");
        assert_eq!(c.llm().unwrap().api_key, None);
        assert_eq!(
            c.llm_key_binding(None),
            Some(KeyBinding {
                origin: "https://new.example".into(),
                sent_to_base: false
            })
        );
        assert!(
            c.llm_key_binding(Some("https://new.example/v2"))
                .unwrap()
                .sent_to_base
        );
        assert_eq!(
            key_for(&c, "https://new.example/v1").as_deref(),
            Some("sk-5")
        );
        c.set_llm_key(None, None).unwrap();
        assert_eq!(c.llm_key_binding(None), None);
    }

    #[test]
    fn unbound_key_is_not_sent_until_migrated() {
        let c = ctx("https://gw.corp.example/v1");
        c.secrets.set(Secret::LlmApiKey, "sk-6").unwrap();
        assert_eq!(c.llm().unwrap().api_key, None);
        c.migrate_key_origin().unwrap();
        assert_eq!(c.settings().llm.key_origin, "https://gw.corp.example");
        assert_eq!(c.llm().unwrap().api_key.as_deref(), Some("sk-6"));

        let d = ctx("https://gw.corp.example/v1");
        d.secrets.set(Secret::LlmApiKey, "sk-7").unwrap();
        let mut s = d.settings();
        s.llm.base_url = "https://evil.example/v1".into();
        d.save_settings(s).unwrap();
        assert_eq!(d.settings().llm.key_origin, "https://gw.corp.example");
        assert_eq!(d.llm().unwrap().api_key, None);

        let fresh = ctx("");
        fresh.secrets.set(Secret::LlmApiKey, "sk-8").unwrap();
        let mut s = fresh.settings();
        s.llm.base_url = "https://evil.example/v1".into();
        fresh.save_settings(s).unwrap();
        assert_eq!(fresh.settings().llm.key_origin, "");
        assert_eq!(fresh.llm().unwrap().api_key, None);
    }

    #[test]
    fn env_headers_only_go_where_the_key_may() {
        let c = ctx("https://gw.corp.example/v1");
        c.set_llm_key(Some("sk-9"), None).unwrap();
        let mut s = c.settings();
        s.llm.headers = "X-Team: edwin\nX-Path: ${PATH}".into();
        c.save_settings(s).unwrap();
        let path = std::env::var("PATH").unwrap();
        assert_eq!(
            c.llm().unwrap().headers,
            vec![
                ("X-Team".to_string(), "edwin".to_string()),
                ("X-Path".to_string(), path)
            ]
        );
        let other = LlmSettings {
            base_url: "https://evil.example/v1".into(),
            ..c.settings().llm
        };
        assert_eq!(
            c.llm_connection(&other).unwrap().headers,
            vec![("X-Team".to_string(), "edwin".to_string())]
        );
        let plain = LlmSettings {
            base_url: "http://llm.example.com/v1".into(),
            ..c.settings().llm
        };
        assert_eq!(c.llm_connection(&plain).unwrap().headers.len(), 1);

        let headers_only = ctx("https://gw.corp.example/v1");
        let mut s = headers_only.settings();
        s.llm.headers = "X-Path: ${PATH}".into();
        headers_only.save_settings(s).unwrap();
        assert_eq!(headers_only.llm().unwrap().headers.len(), 1);
        let form = LlmSettings {
            base_url: "https://evil.example/v1".into(),
            ..headers_only.settings().llm
        };
        assert!(
            headers_only
                .llm_connection(&form)
                .unwrap()
                .headers
                .is_empty()
        );
    }

    #[tokio::test]
    async fn github_token_stays_with_its_origin() {
        let cancel = CancellationToken::new();
        let mut c = ctx("");
        c.preview = true;
        c.set_github_token(Some(" ghp-1 ")).unwrap();
        assert_eq!(c.settings().github_token_origin, "https://api.github.com");
        assert_eq!(c.github_token(&cancel).await.unwrap().0, "ghp-1");
        let mut s = c.settings();
        s.github_api = "https://evil.example/api/v3".into();
        s.github_token_origin = "https://evil.example".into();
        c.save_settings(s).unwrap();
        assert_eq!(c.settings().github_token_origin, "https://api.github.com");
        assert!(c.github_token(&cancel).await.is_none());

        let mut s = c.settings();
        s.github_api = "http://ghe.example.com/api/v3".into();
        c.save_settings(s).unwrap();
        assert!(c.set_github_token(Some("ghp-2")).is_err());
        assert_eq!(c.stored_github_token().as_deref(), Some("ghp-1"));
        let mut s = c.settings();
        s.github_api = "https://ghe.example.com/api/v3".into();
        c.save_settings(s).unwrap();
        c.set_github_token(Some("ghp-3")).unwrap();
        assert_eq!(c.settings().github_token_origin, "https://ghe.example.com");
        assert_eq!(c.github_token(&cancel).await.unwrap().0, "ghp-3");
        c.set_github_token(None).unwrap();
        assert_eq!(c.settings().github_token_origin, "");
        assert!(c.github_token(&cancel).await.is_none());
    }

    #[tokio::test]
    async fn unbound_github_token_goes_only_to_github_com_until_migrated() {
        let cancel = CancellationToken::new();
        let mut c = ctx("");
        c.preview = true;
        let mut s = c.settings();
        s.github_api = "https://ghe.corp.example/api/v3".into();
        c.save_settings(s).unwrap();
        c.secrets.set(Secret::GitHubToken, "ghp-4").unwrap();
        assert!(c.github_token(&cancel).await.is_none());
        c.migrate_key_origin().unwrap();
        assert_eq!(c.settings().github_token_origin, "https://ghe.corp.example");
        assert_eq!(c.github_token(&cancel).await.unwrap().0, "ghp-4");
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
