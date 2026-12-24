//! User settings (JSON file) and secrets (OS credential store).

use serde::de::DeserializeOwned;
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
    /// Origin ("https://host:port") the stored GitHub token was saved for;
    /// the token is not sent anywhere else. Empty: https://api.github.com.
    /// Set by [`crate::Context::set_github_token`].
    pub github_token_origin: String,
    /// Interpret requests with the LLM when one is configured.
    #[serde(alias = "useClaude")]
    pub use_llm: bool,
    /// OpenAI-compatible API used to interpret requests and run web tasks.
    pub llm: LlmSettings,
    /// Hide the launcher when it loses focus.
    pub hide_on_blur: bool,
    /// Check the public Windows release channel for new versions.
    pub auto_update: bool,
    /// Browser for web tasks: "auto", "edge", "chrome" or a path to the executable.
    pub browser: String,
    /// Let web tasks change things on sites, each action after approval. Off:
    /// only links, searches and controls known to show more are used.
    pub web_writes: bool,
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
            github_token_origin: String::new(),
            use_llm: true,
            llm: LlmSettings::default(),
            hide_on_blur: true,
            auto_update: true,
            browser: "auto".into(),
            web_writes: false,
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
    /// Origin ("https://host:port") the stored API key was saved for; the
    /// key is not sent anywhere else. Set by [`crate::Context::set_llm_key`].
    pub key_origin: String,
}

impl Default for LlmSettings {
    fn default() -> Self {
        Self {
            base_url: String::new(),
            model: String::new(),
            api_key_header: "Authorization".into(),
            headers: String::new(),
            vision: true,
            key_origin: String::new(),
        }
    }
}

impl Settings {
    pub fn load(path: &Path) -> Self {
        Self::load_checked(path).0
    }

    /// The settings, and a message when the file could not be read: a file
    /// that does not parse is copied aside first so a later save cannot lose it.
    pub fn load_checked(path: &Path) -> (Self, Option<String>) {
        let (s, problem) = read_json(path);
        (s.unwrap_or_default(), problem)
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        write_atomic(
            path,
            serde_json::to_string_pretty(self)
                .unwrap_or_default()
                .as_bytes(),
        )
    }

    pub fn roots(&self) -> Vec<PathBuf> {
        let mut r: Vec<PathBuf> = self.scan_roots.iter().map(PathBuf::from).collect();
        r.extend(crate::repos::default_roots());
        r
    }
}

/// Parse a JSON file. A missing file is `(None, None)`; one that does not
/// parse is backed up and reported.
pub(crate) fn read_json<T: DeserializeOwned>(path: &Path) -> (Option<T>, Option<String>) {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (None, None),
        Err(e) => {
            return (
                None,
                Some(format!("{}을(를) 읽을 수 없습니다: {e}", path.display())),
            );
        }
    };
    match serde_json::from_str(text.strip_prefix('\u{feff}').unwrap_or(&text)) {
        Ok(v) => (Some(v), None),
        Err(e) => {
            let msg = match backup(path) {
                Ok(b) => format!(
                    "{}이(가) 손상되어 기본값을 씁니다 ({e}). 원본은 {}에 보관했습니다",
                    path.display(),
                    b.display()
                ),
                Err(be) => format!(
                    "{}이(가) 손상되어 기본값을 씁니다 ({e}). 백업 실패: {be}",
                    path.display()
                ),
            };
            eprintln!("{msg}");
            (None, Some(msg))
        }
    }
}

/// Copy `path` to `<name>.bak`, or `<name>.<secs>[-n].bak` when that exists.
fn backup(path: &Path) -> std::io::Result<PathBuf> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let mut target = path.with_file_name(format!("{name}.bak"));
    if target.exists() {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        target = path.with_file_name(format!("{name}.{secs}.bak"));
        let mut n = 1;
        while target.exists() {
            n += 1;
            target = path.with_file_name(format!("{name}.{secs}-{n}.bak"));
        }
    }
    std::fs::copy(path, &target)?;
    Ok(target)
}

/// Write through a temporary file and rename, so a crash never leaves a
/// half-written file.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.{}.tmp", uuid::Uuid::new_v4()));
    if let Err(e) = std::fs::write(&tmp, bytes).and_then(|_| std::fs::rename(&tmp, path)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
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
pub struct KeyringStore(pub String);

impl SecretStore for KeyringStore {
    fn get(&self, s: Secret) -> Option<String> {
        keyring::Entry::new(&self.0, s.account())
            .ok()?
            .get_password()
            .ok()
    }
    fn set(&self, s: Secret, value: &str) -> anyhow::Result<()> {
        keyring::Entry::new(&self.0, s.account())?.set_password(value)?;
        Ok(())
    }
    fn delete(&self, s: Secret) -> anyhow::Result<()> {
        match keyring::Entry::new(&self.0, s.account())?.delete_credential() {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corrupt_settings_are_kept_aside() {
        let dir = std::env::temp_dir().join(format!("edwin-settings-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        std::fs::write(&path, "{ broken").unwrap();
        let (s, problem) = Settings::load_checked(&path);
        assert_eq!(s.hotkey, Settings::default().hotkey);
        assert!(problem.is_some());
        assert_eq!(
            std::fs::read_to_string(dir.join("settings.json.bak")).unwrap(),
            "{ broken"
        );
        let _ = Settings::load_checked(&path);
        let _ = Settings::load_checked(&path);
        s.save(&path).unwrap();
        let backups = std::fs::read_dir(&dir)
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".bak")
            })
            .count();
        let (again, problem) = Settings::load_checked(&path);
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(backups, 3);
        assert!(problem.is_none());
        assert_eq!(again.hotkey, s.hotkey);
    }

    #[test]
    fn settings_with_a_bom_load() {
        let dir = std::env::temp_dir().join(format!("edwin-settings-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        std::fs::write(&path, "\u{feff}{\"useLlm\": false}").unwrap();
        let (s, problem) = Settings::load_checked(&path);
        std::fs::remove_dir_all(&dir).ok();
        assert!(problem.is_none(), "{problem:?}");
        assert!(!s.use_llm);
    }
}
