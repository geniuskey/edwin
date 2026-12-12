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
    /// Interpret requests with Claude when an API key is available.
    pub use_claude: bool,
    /// Hide the launcher when it loses focus.
    pub hide_on_blur: bool,
    /// Browser for web tasks: "auto", "edge", "chrome" or a path to the executable.
    pub browser: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            hotkey: "Ctrl+Alt+Space".into(),
            scan_roots: vec![],
            github_api: "https://api.github.com".into(),
            use_claude: true,
            hide_on_blur: true,
            browser: "auto".into(),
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
    AnthropicKey,
}

impl Secret {
    fn account(self) -> &'static str {
        match self {
            Self::GitHubToken => "github-token",
            Self::AnthropicKey => "anthropic-api-key",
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
