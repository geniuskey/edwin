//! User settings (JSON file) and secrets (OS credential store).

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// Global shortcut, e.g. "Ctrl+Alt+Space".
    pub hotkey: String,
    /// Extra folders to search for repositories, before the defaults.
    pub scan_roots: Vec<String>,
    /// GitHub REST base URL; change for GitHub Enterprise Server.
    pub github_api: String,
    /// Interpret requests with the LLM when one is configured.
    #[serde(alias = "useClaude")]
    pub use_llm: bool,
    /// OpenAI-compatible API used to interpret requests and run web tasks.
    pub llm: LlmSettings,
    /// Hide the launcher when it loses focus.
    pub hide_on_blur: bool,
    /// Browser for web tasks: "auto", "edge", "chrome" or a path to the executable.
    pub browser: String,
    /// Shared skill folders (a team share, a synced repository), in order.
    pub skill_dirs: Vec<String>,
    /// Skills not to load, by name.
    pub disabled_skills: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            hotkey: "Ctrl+Alt+Space".into(),
            scan_roots: vec![],
            github_api: "https://api.github.com".into(),
            use_llm: true,
            llm: LlmSettings::default(),
            hide_on_blur: true,
            browser: "auto".into(),
            skill_dirs: vec![],
            disabled_skills: vec![],
        }
    }
}

/// An OpenAI-compatible Chat Completions API. The key itself lives in the
/// credential store ([`Secret::LlmApiKey`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LlmSettings {
    /// e.g. https://api.openai.com/v1, http://localhost:11434/v1. A query
    /// string (Azure's api-version) is kept. Empty: OPENAI_BASE_URL, else OpenAI.
    pub base_url: String,
    pub model: String,
    /// Header that carries the key: "Authorization" (Bearer) or e.g. "api-key".
    pub api_key_header: String,
    /// Extra headers, one "Name: value" per line; values may use ${ENV_VAR}.
    pub headers: String,
    /// The model accepts images, so web tasks can use screenshots.
    pub vision: bool,
}

impl Default for LlmSettings {
    fn default() -> Self {
        Self {
            base_url: String::new(),
            model: String::new(),
            api_key_header: "Authorization".into(),
            headers: String::new(),
            vision: true,
        }
    }
}

impl Settings {
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, serde_json::to_string_pretty(self).unwrap_or_default())
    }

    pub fn roots(&self) -> Vec<PathBuf> {
        let mut r: Vec<PathBuf> = self.scan_roots.iter().map(PathBuf::from).collect();
        r.extend(crate::repos::default_roots());
        r
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Secret {
    GitHubToken,
    LlmApiKey,
}

impl Secret {
    fn account(self) -> &'static str {
        match self {
            Self::GitHubToken => "github-token",
            Self::LlmApiKey => "llm-api-key",
        }
    }
}

pub trait SecretStore: Send + Sync {
    fn get(&self, s: Secret) -> Option<String>;
    fn set(&self, s: Secret, value: &str) -> anyhow::Result<()>;
    fn delete(&self, s: Secret) -> anyhow::Result<()>;
}

/// Windows Credential Manager / macOS Keychain / Secret Service.
pub struct KeyringStore;

const SERVICE: &str = "com.euiyun.edwin";

impl SecretStore for KeyringStore {
    fn get(&self, s: Secret) -> Option<String> {
        keyring::Entry::new(SERVICE, s.account())
            .ok()?
            .get_password()
            .ok()
    }
    fn set(&self, s: Secret, value: &str) -> anyhow::Result<()> {
        keyring::Entry::new(SERVICE, s.account())?.set_password(value)?;
        Ok(())
    }
    fn delete(&self, s: Secret) -> anyhow::Result<()> {
        match keyring::Entry::new(SERVICE, s.account())?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
}

/// In-memory store for tests and the CLI.
#[derive(Default)]
pub struct MemoryStore(std::sync::Mutex<std::collections::HashMap<&'static str, String>>);

impl SecretStore for MemoryStore {
    fn get(&self, s: Secret) -> Option<String> {
        self.0.lock().unwrap().get(s.account()).cloned()
    }
    fn set(&self, s: Secret, value: &str) -> anyhow::Result<()> {
        self.0
            .lock()
            .unwrap()
            .insert(s.account(), value.to_string());
        Ok(())
    }
    fn delete(&self, s: Secret) -> anyhow::Result<()> {
        self.0.lock().unwrap().remove(s.account());
        Ok(())
    }
}
