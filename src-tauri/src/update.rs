//! Only the backend selects an installer. The webview can accept the version
//! it was shown, but cannot supply a download URL or a signing key.
use super::AppState;
use std::time::Duration;
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_updater::{Update, UpdaterExt};
use tokio::sync::{Mutex, RwLock, RwLockReadGuard};

const BUSY: &str = "업데이트 확인 또는 설치가 진행 중입니다.";
const ACTIVE: &str = "진행 중인 작업과 녹화를 마친 뒤 다시 시도하세요.";

pub struct Updates {
    pub enabled: bool,
    pending: Mutex<Option<Update>>,
    // Starting a job and checking for active jobs must not race with installation.
    installing: RwLock<()>,
}

impl Updates {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            pending: Mutex::new(None),
            installing: RwLock::new(()),
        }
    }

    pub fn allow_work(&self) -> Result<RwLockReadGuard<'_, ()>, String> {
        self.installing.try_read().map_err(|_| BUSY.to_string())
    }

    fn pending(&self) -> Result<tokio::sync::MutexGuard<'_, Option<Update>>, String> {
        if !self.enabled {
            return Err("이 배포판은 공개 업데이트를 사용하지 않습니다.".into());
        }
        self.pending.try_lock().map_err(|_| BUSY.to_string())
    }
}

fn official_installer(version: &str, url: &str) -> bool {
    !version.contains(['-', '+'])
        && url
            == format!(
                "https://github.com/geniuskey/edwin/releases/download/v{version}/Edwin_x64-setup.exe"
            )
}

#[tauri::command]
pub async fn check_update(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Option<String>, String> {
    let mut pending = state.updates.pending()?;
    let updater = app
        .updater_builder()
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| e.to_string())?;
    let update = updater
        .check()
        .await
        .map_err(|e| format!("업데이트를 확인하지 못했습니다. {e}"))?;
    if let Some(u) = &update
        && !official_installer(&u.version, u.download_url.as_str())
    {
        return Err("공식 Edwin 설치 파일 주소가 아닙니다.".into());
    }
    *pending = update;
    Ok(pending.as_ref().map(|u| u.version.clone()))
}

#[tauri::command]
pub async fn install_update(
    app: AppHandle,
    state: State<'_, AppState>,
    version: String,
) -> Result<(), String> {
    let mut pending = state.updates.pending()?;
    let update = pending
        .as_mut()
        .filter(|u| u.version == version)
        .ok_or("설치할 버전을 다시 확인하세요.")?;
    let _exclusive = state.updates.installing.try_write().map_err(|_| ACTIVE)?;
    if state.jobs.active_count() > 0 || state.recorder.lock().unwrap().is_some() {
        return Err(ACTIVE.into());
    }
    update.timeout = Some(Duration::from_secs(180));
    let mut received = 0u64;
    let mut last = None;
    let bytes = update
        .download(
            |len, total| {
                received += len as u64;
                if let Some(size) = total.filter(|n| *n > 0) {
                    let percent = (100 * received / size).min(100);
                    if last != Some(percent) {
                        let _ = app.emit("update-progress", percent);
                        last = Some(percent);
                    }
                }
            },
            || {},
        )
        .await
        .map_err(|e| format!("설치 파일 다운로드 또는 서명 확인에 실패했습니다. {e}"))?;
    // Only close the browser after Tauri has verified the file and signed version.
    state.jobs.context().browser.shutdown().await;
    update
        .install(bytes)
        .map_err(|e| format!("업데이트를 설치하지 못했습니다. {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_versioned_stable_installer_is_accepted() {
        let url = "https://github.com/geniuskey/edwin/releases/download/v1.2.3/Edwin_x64-setup.exe";
        assert!(official_installer("1.2.3", url));
        assert!(!official_installer("1.2.4", url));
        assert!(!official_installer(
            "1.2.3",
            &url.replace("geniuskey", "other")
        ));
        assert!(!official_installer(
            "1.2.3-beta",
            &url.replace("1.2.3", "1.2.3-beta")
        ));
    }

    #[test]
    fn disabled_channels_and_busy_sessions_are_guarded() {
        assert!(Updates::new(false).pending().is_err());
        let updates = Updates::new(true);
        let work = updates.allow_work().unwrap();
        assert!(updates.installing.try_write().is_err());
        drop(work);
        let _install = updates.installing.try_write().unwrap();
        assert!(updates.allow_work().is_err());
        let _check = updates.pending().unwrap();
        assert!(updates.pending().is_err());
    }
}
