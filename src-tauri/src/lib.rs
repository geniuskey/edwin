//! Edwin desktop shell: tray icon, global shortcut, launcher window and the
//! commands the UI calls. The work itself lives in `edwin-core`.

mod overlay;
mod update;

use edwin_core::CancellationToken;
use edwin_core::context::TokenSource;
use edwin_core::edition::{Bundle, Edition, Feature};
use edwin_core::guide::Surface;
use edwin_core::launcher::{OpenWith, RepoHit, RepoIndex, UsageLog};
use edwin_core::model::{DesktopGuideView, Job, JobStatus, Response};
use edwin_core::settings::{KeyringStore, Secret, Settings};
use edwin_core::skill::recording::{self, DraftStep};
use edwin_core::skill::search::{Scope, SkillHit, SkillIndex};
use edwin_core::{Context, EventSink, JobManager};
use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::webview::PageLoadEvent;
use tauri::{AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, WindowEvent};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_opener::OpenerExt;

const TRAY_ID: &str = "edwin-tray";
/// Passed by the login item so a sign-in start stays quietly in the tray.
const AUTOSTART_ARG: &str = "--autostart";

struct AppState {
    updates: update::Updates,
    jobs: JobManager,
    recorder: Mutex<Option<CancellationToken>>,
    /// Keep the launcher open while a native dialog has focus.
    pinned: AtomicBool,
    /// Hide on blur only after the shown launcher really got focus: Windows may
    /// refuse focus to a window shown from the background.
    focused_since_show: AtomicBool,
    /// Opened by hand: show the launcher once its page has loaded.
    show_on_load: AtomicBool,
    hotkey: Mutex<Option<String>>,
    repos: Arc<RepoIndex>,
    skills: SkillIndex,
}

struct TauriSink {
    app: AppHandle,
}

fn launcher_visible(app: &AppHandle) -> bool {
    app.get_webview_window("main")
        .map(|w| w.is_visible().unwrap_or(false) && w.is_focused().unwrap_or(false))
        .unwrap_or(false)
}

impl EventSink for TauriSink {
    /// The overlay comes down when its own job finishes (see `job_updated`),
    /// never because another guide ended.
    fn desktop_guide(&self, view: Option<&DesktopGuideView>) {
        if let Some(v) = view {
            overlay::update(&self.app, v);
        }
    }

    fn jobs_removed(&self, ids: &[String]) {
        let _ = self.app.emit("jobs-removed", ids);
    }

    fn job_updated(&self, job: &Job, previous: JobStatus) {
        let _ = self.app.emit("job-updated", job);
        if job.status.is_finished() {
            overlay::close(&self.app, &job.id);
        }
        if job.status == previous {
            return;
        }
        refresh_tray(&self.app);
        // Tell the user when a job they cannot see needs them or finished.
        if launcher_visible(&self.app) {
            return;
        }
        let body = match job.status {
            JobStatus::NeedsInput => "선택이 필요합니다",
            JobStatus::AwaitingApproval => "변경 승인이 필요합니다",
            JobStatus::Succeeded => "완료했습니다",
            JobStatus::Failed => "실패했습니다",
            _ => return,
        };
        let detail = job.summary.clone().unwrap_or_else(|| job.request.clone());
        let _ = self
            .app
            .notification()
            .builder()
            .title(format!("Edwin: {body}"))
            .body(detail)
            .show();
    }
}

fn refresh_tray(app: &AppHandle) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let n = state.jobs.active_count();
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        if state.jobs.context().is_preview() {
            return;
        }
        let hotkey = state.hotkey.lock().unwrap().clone().unwrap_or_default();
        let tip = if n > 0 {
            format!("Edwin — 진행 중인 작업 {n}개")
        } else {
            format!("Edwin — {hotkey}로 열기")
        };
        let _ = tray.set_tooltip(Some(tip));
    }
}

fn show_launcher(app: &AppHandle) {
    let Some(w) = app.get_webview_window("main") else {
        return;
    };
    // Open on the monitor under the mouse, horizontally centered, near the top.
    if let Ok(cursor) = app.cursor_position()
        && let Ok(Some(m)) = app.monitor_from_point(cursor.x, cursor.y)
        && let Ok(size) = w.outer_size()
    {
        let area = m.work_area();
        let x = area.position.x + (area.size.width as i32 - size.width as i32) / 2;
        let y = area.position.y + (area.size.height as f64 * 0.16) as i32;
        let _ = w.set_position(PhysicalPosition::new(x, y));
    }
    if let Some(state) = app.try_state::<AppState>() {
        state.focused_since_show.store(false, Ordering::SeqCst);
    }
    let _ = w.unminimize();
    let _ = w.show();
    let _ = w.set_focus();
    // Already focused windows get no new Focused(true) event.
    if w.is_focused().unwrap_or(false)
        && let Some(state) = app.try_state::<AppState>()
    {
        state.focused_since_show.store(true, Ordering::SeqCst);
    }
    let _ = app.emit("launcher-shown", ());
}

fn hide_launcher(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.hide();
    }
}

fn toggle_launcher(app: &AppHandle) {
    if launcher_visible(app) {
        hide_launcher(app)
    } else {
        show_launcher(app)
    }
}

fn register_hotkey(app: &AppHandle, hotkey: &str) -> Result<(), String> {
    let gs = app.global_shortcut();
    let state = app.state::<AppState>();
    let previous = state.hotkey.lock().unwrap().take();
    if let Some(old) = previous.as_deref() {
        let _ = gs.unregister(old);
    }
    let result = gs
        .on_shortcut(hotkey, |app, _shortcut, event| {
            if event.state == ShortcutState::Pressed {
                toggle_launcher(app);
            }
        })
        .map_err(|e| format!("단축키 {hotkey}를 등록할 수 없습니다: {e}"));
    match &result {
        Ok(()) => *state.hotkey.lock().unwrap() = Some(hotkey.to_string()),
        Err(_) => {
            // Put the old one back so the launcher stays reachable.
            if let Some(old) = previous {
                let restored = gs
                    .on_shortcut(old.as_str(), |app, _s, e| {
                        if e.state == ShortcutState::Pressed {
                            toggle_launcher(app);
                        }
                    })
                    .is_ok();
                if restored {
                    *state.hotkey.lock().unwrap() = Some(old);
                }
            }
        }
    }
    refresh_tray(app);
    result
}

/// Rescan repositories in the background; tell the UI when done.
fn refresh_repos(app: &AppHandle, max_age: std::time::Duration) {
    let state = app.state::<AppState>();
    if !state.jobs.context().enabled(Feature::Repos) {
        return;
    }
    let roots = state.jobs.context().settings().roots();
    let app = app.clone();
    state.repos.refresh(roots, max_age, move || {
        let _ = app.emit("repos-indexed", ());
    });
}

// ---- commands -------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SearchResult {
    skills: Vec<SkillHit>,
    /// Skills that matched, before the limit.
    skill_matches: usize,
    /// Built-in tasks and skills there are.
    skill_total: usize,
    repos: Vec<RepoHit>,
    /// The first scan is still running.
    indexing: bool,
    /// The skill the rules would run for this request.
    picked: Option<String>,
}

/// What the launcher lists for `query`: a few of each kind, or all of one
/// kind for the scopes "skills" and "repos".
#[tauri::command(async)]
fn launcher_search(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
    query: String,
    scope: Option<Scope>,
) -> SearchResult {
    let scope = scope.unwrap_or_default();
    let query = query.trim();
    refresh_repos(&app, std::time::Duration::from_secs(300));
    let found = state.skills.search(state.jobs.context(), query, scope);
    let repos = match scope {
        Scope::All if query.is_empty() => vec![],
        Scope::All => state.repos.search(query, 5),
        Scope::Repos => state.repos.search(query, 20),
        Scope::Skills => vec![],
    };
    SearchResult {
        skills: found.hits,
        skill_matches: found.matches,
        skill_total: found.total,
        repos,
        indexing: state.repos.indexing(),
        picked: found.picked,
    }
}

/// Open a found repository: "editor", "terminal", "folder" or "web".
#[tauri::command]
async fn launcher_open(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
    path: String,
    with: String,
) -> Result<String, String> {
    state.jobs.context().require(Feature::Repos)?;
    let repo = state
        .repos
        .get(&path)
        .ok_or("목록에 없는 저장소입니다. 다시 검색하세요.")?;
    let shell = &state.jobs.context().shell;
    let open_with = async |w: OpenWith| {
        match edwin_core::launcher::open_with(&repo.path, w, shell.path().as_ref()) {
            Ok(v) => Ok(v),
            Err(_) => {
                // Installed after Edwin started: read PATH again.
                shell.refresh().await;
                edwin_core::launcher::open_with(&repo.path, w, shell.path().as_ref())
            }
        }
    };
    let opened = match with.as_str() {
        "editor" => open_with(OpenWith::Editor).await?,
        "terminal" => open_with(OpenWith::Terminal).await?,
        "folder" => {
            app.opener()
                .open_path(repo.path.display().to_string(), None::<&str>)
                .map_err(|e| e.to_string())?;
            "탐색기".into()
        }
        "web" => {
            let url = repo
                .remote
                .as_deref()
                .and_then(edwin_core::launcher::web_url)
                .ok_or("원격 저장소 주소가 없습니다")?;
            app.opener()
                .open_url(url, None::<&str>)
                .map_err(|e| e.to_string())?;
            "브라우저".into()
        }
        other => return Err(format!("알 수 없는 열기 방식: {other}")),
    };
    state.repos.record_open(&repo.path);
    hide_launcher(&app);
    Ok(opened)
}

/// Start a request. With `skill`, the skill or built-in task picked in the
/// launcher runs it without interpretation.
#[tauri::command]
async fn submit_request(
    state: tauri::State<'_, AppState>,
    text: String,
    skill: Option<String>,
) -> Result<String, String> {
    let _idle = state.updates.allow_work()?;
    let Some(name) = skill.filter(|s| !s.trim().is_empty()) else {
        if text.trim().is_empty() {
            return Err("요청을 입력하세요".into());
        }
        return Ok(state.jobs.submit(&text));
    };
    let id = state.jobs.submit_with(&text, &name)?;
    state.skills.record(&name);
    Ok(id)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SkillsLoaded {
    /// Built-in tasks and skills the launcher can search.
    count: usize,
    /// Skills that could not be loaded.
    errors: Vec<String>,
    /// The personal skills folder.
    dir: Option<String>,
}

/// Read the skill folders again.
#[tauri::command(async)]
fn refresh_skills(state: tauri::State<'_, AppState>) -> SkillsLoaded {
    let ctx = state.jobs.context();
    if let Some(d) = &ctx.skills_dir {
        let _ = std::fs::create_dir_all(d);
    }
    let loaded = state.skills.reload(ctx);
    SkillsLoaded {
        count: loaded.count(),
        errors: loaded.errors.clone(),
        dir: ctx.skills_dir.as_ref().map(|d| d.display().to_string()),
    }
}

#[tauri::command]
async fn record_guide(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
    start: String,
) -> Result<edwin_core::browser::recorder::Recording, String> {
    let _idle = state.updates.allow_work()?;
    state.jobs.context().require(Feature::Recorder)?;
    recording::start_url(&start)?;
    let stop = CancellationToken::new();
    {
        let mut active = state.recorder.lock().unwrap();
        if active.is_some() {
            return Err("이미 녹화 중입니다".into());
        }
        *active = Some(stop.clone());
    }
    hide_launcher(&app);
    let ctx = state.jobs.context();
    let result = ctx
        .browser
        .record_guide(&ctx.settings().browser, &start, stop)
        .await;
    state.recorder.lock().unwrap().take();
    show_launcher(&app);
    result.map_err(|e| e.to_string())
}

#[tauri::command]
fn stop_recording(state: tauri::State<'_, AppState>) {
    if let Some(stop) = state.recorder.lock().unwrap().as_ref() {
        stop.cancel();
    }
}

#[tauri::command(async)]
fn save_recording(
    state: tauri::State<'_, AppState>,
    title: String,
    start: String,
    steps: Vec<DraftStep>,
) -> Result<String, String> {
    let ctx = state.jobs.context();
    ctx.require(Feature::Recorder)?;
    let dir = ctx
        .skills_dir
        .as_deref()
        .ok_or("개인 스킬 폴더가 없습니다")?;
    recording::save(dir, &title, &start, &steps)
}

#[tauri::command]
async fn start_guide(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
    id: String,
) -> Result<String, String> {
    let _idle = state.updates.allow_work()?;
    let job = state.jobs.submit_guide(&id)?;
    state.skills.record(&id);
    // A desktop guide is drawn over Windows: get out of its way.
    if state
        .jobs
        .context()
        .skill(&id)
        .and_then(|s| s.guide)
        .is_some_and(|g| g.surface == Surface::Desktop)
    {
        hide_launcher(&app);
    }
    Ok(job)
}

#[tauri::command]
fn list_jobs(state: tauri::State<'_, AppState>) -> Vec<Job> {
    state.jobs.list()
}

#[tauri::command]
fn respond(
    state: tauri::State<'_, AppState>,
    job_id: String,
    response: Response,
) -> Result<(), String> {
    state.jobs.respond(&job_id, response)
}

#[tauri::command]
fn cancel_job(state: tauri::State<'_, AppState>, job_id: String) -> bool {
    state.jobs.cancel(&job_id)
}

#[tauri::command]
fn clear_finished(app: AppHandle, state: tauri::State<'_, AppState>) {
    state.jobs.clear_finished();
    let _ = app.emit("jobs-cleared", ());
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SettingsView {
    updates_enabled: bool,
    edition: Option<Edition>,
    preview: bool,
    settings: Settings,
    active_hotkey: Option<String>,
    llm_key_stored: bool,
    /// Where the stored key may be sent, and whether that is the saved API address.
    llm_key_binding: Option<edwin_core::context::KeyBinding>,
    llm_key_from_env: bool,
    github_token_stored: bool,
    /// The browser web tasks would use with the current setting.
    browser_path: Option<String>,
    browser_profile: String,
    version: String,
    autostart: bool,
}

#[tauri::command(async)]
fn get_settings(app: AppHandle, state: tauri::State<'_, AppState>) -> SettingsView {
    let ctx = state.jobs.context();
    SettingsView {
        updates_enabled: state.updates.enabled,
        edition: ctx.edition().cloned(),
        preview: ctx.is_preview(),
        settings: ctx.settings(),
        active_hotkey: state.hotkey.lock().unwrap().clone(),
        llm_key_stored: ctx.secrets.get(Secret::LlmApiKey).is_some(),
        llm_key_binding: ctx.llm_key_binding(None),
        llm_key_from_env: ctx.edition().is_none()
            && std::env::var("OPENAI_API_KEY").is_ok_and(|k| !k.is_empty()),
        github_token_stored: ctx.secrets.get(Secret::GitHubToken).is_some(),
        browser_path: edwin_core::browser::find_executable(&ctx.settings().browser)
            .map(|p| p.display().to_string()),
        browser_profile: ctx.browser.profile.display().to_string(),
        version: app.package_info().version.to_string(),
        autostart: !ctx.is_preview() && app.autolaunch().is_enabled().unwrap_or(false),
    }
}

#[tauri::command]
fn set_autostart(app: AppHandle, enabled: bool) -> Result<(), String> {
    if app.state::<AppState>().jobs.context().is_preview() {
        return Err("직원 화면에서는 자동 시작을 설정할 수 없습니다".into());
    }
    let al = app.autolaunch();
    if enabled { al.enable() } else { al.disable() }
        .map_err(|e| format!("자동 시작을 바꿀 수 없습니다: {e}"))
}

/// "auto", "edge", "chrome", or a path to msedge.exe / chrome.exe: the setting
/// is launched as a program, so nothing else may go there.
fn is_allowed_browser(pref: &str) -> bool {
    let pref = pref.trim();
    if pref.is_empty() || ["auto", "edge", "chrome"].contains(&pref) {
        return true;
    }
    std::path::Path::new(pref)
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| {
            ["msedge.exe", "chrome.exe"]
                .iter()
                .any(|x| n.eq_ignore_ascii_case(x))
        })
}

/// Saves the settings even when the hotkey cannot be registered; that failure
/// comes back as a warning (`Ok(Some(..))`).
#[tauri::command]
fn save_settings(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
    settings: Settings,
) -> Result<Option<String>, String> {
    edwin_core::llm::parse_headers(&settings.llm.headers).map_err(|e| format!("추가 헤더: {e}"))?;
    let previous = state.jobs.context().settings();
    if previous.browser != settings.browser && !is_allowed_browser(&settings.browser) {
        return Err("브라우저는 Edge(msedge.exe)나 Chrome(chrome.exe)만 지정할 수 있습니다".into());
    }
    let hotkey_changed = previous.hotkey != settings.hotkey
        || state.hotkey.lock().unwrap().as_deref() != Some(settings.hotkey.as_str());
    let roots_changed = previous.scan_roots != settings.scan_roots;
    let mut settings = settings;
    let mut warning = None;
    if !state.jobs.context().is_preview()
        && hotkey_changed
        && let Err(e) = register_hotkey(&app, &settings.hotkey)
    {
        // Keep the shortcut that works, so the next start registers it too.
        if let Some(active) = state.hotkey.lock().unwrap().clone() {
            settings.hotkey = active;
        }
        warning = Some(e);
    }
    state
        .jobs
        .context()
        .save_settings(settings)
        .map_err(|e| format!("설정을 저장할 수 없습니다: {e}"))?;
    // Skill folders or the disabled list may have changed.
    state.skills.invalidate();
    if roots_changed {
        refresh_repos(&app, std::time::Duration::ZERO);
    }
    Ok(warning)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GitHubStatus {
    connected: bool,
    login: Option<String>,
    source: Option<TokenSource>,
    source_label: Option<String>,
    error: Option<String>,
}

#[tauri::command]
async fn github_status(state: tauri::State<'_, AppState>) -> Result<GitHubStatus, String> {
    let ctx = state.jobs.context().clone();
    let cancel = CancellationToken::new();
    ctx.require(Feature::Github)?;
    let Some((token, source)) = ctx.github_token(&cancel).await else {
        return Ok(GitHubStatus {
            connected: false,
            login: None,
            source: None,
            source_label: None,
            error: None,
        });
    };
    match ctx.github(token).login().await {
        Ok(login) => Ok(GitHubStatus {
            connected: true,
            login: Some(login),
            source: Some(source),
            source_label: Some(source.label().into()),
            error: None,
        }),
        Err(e) => Ok(GitHubStatus {
            connected: false,
            login: None,
            source: Some(source),
            source_label: Some(source.label().into()),
            error: Some(e.to_string()),
        }),
    }
}

/// Check the token against GitHub, then keep it in the OS credential store.
#[tauri::command]
async fn github_connect(
    state: tauri::State<'_, AppState>,
    token: String,
) -> Result<String, String> {
    state.jobs.context().require(Feature::Github)?;
    let token = token.trim().to_string();
    if token.is_empty() {
        return Err("토큰을 입력하세요".into());
    }
    let ctx = state.jobs.context().clone();
    let login = ctx
        .github(token.clone())
        .login()
        .await
        .map_err(|e| e.to_string())?;
    ctx.secrets
        .set(Secret::GitHubToken, &token)
        .map_err(|e| format!("토큰을 저장할 수 없습니다: {e}"))?;
    Ok(login)
}

#[tauri::command]
fn github_disconnect(state: tauri::State<'_, AppState>) -> Result<(), String> {
    state.jobs.context().require(Feature::Github)?;
    state
        .jobs
        .context()
        .secrets
        .delete(Secret::GitHubToken)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn set_llm_key(
    state: tauri::State<'_, AppState>,
    key: Option<String>,
    base_url: Option<String>,
) -> Result<(), String> {
    state
        .jobs
        .context()
        .set_llm_key(key.as_deref(), base_url.as_deref())
}

/// Send a short request with the saved LLM settings; returns a status line.
#[tauri::command]
async fn llm_test(state: tauri::State<'_, AppState>) -> Result<String, String> {
    let ctx = state.jobs.context().clone();
    let cfg = ctx.llm()?;
    let (reply, took) = edwin_core::llm::test(&ctx.http, &cfg)
        .await
        .map_err(|e| e.to_string())?;
    Ok(format!(
        "연결됨: {} · {:.1}초 · 응답 “{}”",
        cfg.model,
        took.as_secs_f32(),
        if reply.is_empty() {
            "(빈 응답)"
        } else {
            reply.as_str()
        }
    ))
}

/// The models the server offers, using the settings form's current values
/// (saved or not) and the stored API key.
#[tauri::command]
async fn llm_models(
    state: tauri::State<'_, AppState>,
    llm: edwin_core::settings::LlmSettings,
) -> Result<Vec<String>, String> {
    let ctx = state.jobs.context().clone();
    let cfg = ctx.llm_connection(&llm)?;
    edwin_core::llm::models(&ctx.http, &cfg)
        .await
        .map_err(|e| e.to_string())
}

/// Open Edwin's own browser window, e.g. to sign in to sites before a web task.
#[tauri::command]
async fn open_browser(state: tauri::State<'_, AppState>) -> Result<String, String> {
    let _idle = state.updates.allow_work()?;
    let ctx = state.jobs.context().clone();
    ctx.require(Feature::Browser)?;
    match ctx.browser.show(&ctx.settings().browser).await {
        Ok(true) => Ok("opened".into()),
        Ok(false) => Ok("busy".into()),
        Err(e) => Err(e.to_string()),
    }
}

/// Start the browser in the background while the user types a request.
#[tauri::command]
async fn warm_browser(state: tauri::State<'_, AppState>) -> Result<(), ()> {
    let _idle = state.updates.allow_work().map_err(|_| ())?;
    let ctx = state.jobs.context().clone();
    if !ctx.enabled(Feature::Browser) {
        return Ok(());
    }
    let _ = ctx.browser.warm(&ctx.settings().browser).await;
    Ok(())
}

#[tauri::command]
fn hide_window(app: AppHandle) {
    hide_launcher(&app);
}

/// Make the launcher as tall as its content, within the screen below it.
#[tauri::command]
fn fit_window(app: AppHandle, height: f64) -> Result<(), String> {
    let w = app
        .get_webview_window("main")
        .ok_or("창을 찾을 수 없습니다")?;
    let scale = w.scale_factor().map_err(|e| e.to_string())?;
    let size = w.inner_size().map_err(|e| e.to_string())?;
    let mut max = f64::INFINITY;
    if let Ok(pos) = w.outer_position()
        && let Ok(Some(m)) = w.current_monitor()
    {
        let area = m.work_area();
        let bottom = area.position.y + area.size.height as i32;
        max = (bottom - pos.y) as f64 / scale;
    }
    let height = fit_height(height, max);
    w.set_size(LogicalSize::new(size.width as f64 / scale, height))
        .map_err(|e| e.to_string())
}

/// The smallest launcher still shows the input bar.
const MIN_HEIGHT: f64 = 96.0;

fn fit_height(wanted: f64, max: f64) -> f64 {
    let wanted = if wanted.is_finite() {
        wanted
    } else {
        MIN_HEIGHT
    };
    wanted.min(max).max(MIN_HEIGHT).round()
}

#[tauri::command]
fn set_pinned(state: tauri::State<'_, AppState>, pinned: bool) {
    state.pinned.store(pinned, Ordering::SeqCst);
}

#[tauri::command]
async fn pick_folder(app: AppHandle) -> Option<String> {
    let state = app.state::<AppState>();
    state.pinned.store(true, Ordering::SeqCst);
    let picker = app.dialog().file().set_title("저장소 폴더 선택");
    let picked = tauri::async_runtime::spawn_blocking(move || picker.blocking_pick_folder())
        .await
        .ok()
        .flatten();
    state.pinned.store(false, Ordering::SeqCst);
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.set_focus();
        if w.is_focused().unwrap_or(false) {
            state.focused_since_show.store(true, Ordering::SeqCst);
        }
    }
    picked
        .and_then(|p| p.into_path().ok())
        .map(|p| p.display().to_string())
}

#[tauri::command]
fn open_url(app: AppHandle, url: String) -> Result<(), String> {
    if app
        .state::<AppState>()
        .jobs
        .context()
        .edition()
        .is_some_and(|e| !e.allows_url(&url))
    {
        return Err("조직에서 허용하지 않은 사이트입니다".into());
    }
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("웹 주소만 열 수 있습니다".into());
    }
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|e| e.to_string())
}

/// Open a job log or the personal skills folder; nothing else.
#[tauri::command]
fn open_path(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
    path: String,
) -> Result<(), String> {
    let ctx = state.jobs.context();
    let target = std::fs::canonicalize(&path).map_err(|_| "파일을 찾을 수 없습니다".to_string())?;
    let canon = |p: &std::path::Path| std::fs::canonicalize(p).ok();
    let is_log = canon(&ctx.log_dir).is_some_and(|d| target.starts_with(&d))
        && target
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("log"));
    let is_skills = ctx.skills_dir.as_deref().and_then(canon).is_some_and(|d| {
        target == d
            || (target.parent() == Some(d.as_path())
                && target.is_dir()
                && target
                    .file_name()
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| s.starts_with("recorded-")))
    });
    if !(is_log || is_skills) {
        return Err("Edwin이 만든 로그나 스킬 폴더만 열 수 있습니다".into());
    }
    // The shell does not open every \\?\ path; the one checked above is the same file.
    app.opener()
        .open_path(path, None::<&str>)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn quit(app: AppHandle) {
    quit_app(&app);
}

/// Close Edwin's browser (when no web task uses it), then exit.
fn quit_app(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        stop_recording(app.state::<AppState>());
        let state = app.state::<AppState>();
        let ctx = state.jobs.context();
        if ctx.is_preview() {
            for job in state.jobs.list() {
                state.jobs.cancel(&job.id);
            }
            // Give cancelled jobs and browser startup time to release the
            // profile before the Builder removes the temporary directory.
            let _ = tokio::time::timeout(std::time::Duration::from_secs(18), async {
                while state.jobs.active_count() > 0 || ctx.browser.try_acquire().is_none() {
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                }
            })
            .await;
        }
        ctx.browser.shutdown().await;
        app.exit(0);
    });
}

// ---- setup ----------------------------------------------------------------

fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Edwin 열기", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "종료", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &PredefinedMenuItem::separator(app)?, &quit])?;
    TrayIconBuilder::with_id(TRAY_ID)
        .icon(app.default_window_icon().cloned().expect("app icon"))
        .tooltip(&app.package_info().name)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, e| match e.id.as_ref() {
            "open" => show_launcher(app),
            "quit" => quit_app(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, e| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = e
            {
                show_launcher(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(edwin_edition)]
    let bundle = Some(
        serde_json::from_str::<Bundle>(include_str!(env!("EDWIN_EDITION_FILE")))
            .expect("배포판 설정"),
    );
    #[cfg(not(edwin_edition))]
    let bundle: Option<Bundle> = None;
    launch(Launch::Installed(bundle));
}

enum Launch {
    Installed(Option<Bundle>),
    Preview { bundle: Bundle, identifier: String },
}

pub const PREVIEW_PREFIX: &str = "com.euiyun.edwin.builder.preview.";

/// Only called by the Builder child process. Installed Edwin has no
/// command-line or file override for its embedded bundle.
pub fn run_employee_preview(bundle: Bundle, identifier: String) {
    assert!(
        identifier
            .strip_prefix(PREVIEW_PREFIX)
            .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric()))
    );
    launch(Launch::Preview { bundle, identifier });
}

fn launch(mode: Launch) {
    let mut context = tauri::generate_context!();
    let mut builder = tauri::Builder::default();
    let preview = matches!(mode, Launch::Preview { .. });
    // Organizational editions must never query or install the public build.
    let updates_enabled = cfg!(all(windows, target_arch = "x86_64", not(debug_assertions)))
        && matches!(mode, Launch::Installed(None));
    if let Launch::Preview { bundle, identifier } = &mode {
        // Tauri also uses this identifier for WebView2's user data directory.
        context.config_mut().identifier.clone_from(identifier);
        context.package_info_mut().name = "Edwin · 직원 화면 체험".into();
        context.package_info_mut().version =
            bundle.edition.version.parse().expect("검증된 배포판 버전");
        context.config_mut().app.windows[0].title = "Edwin · 직원 화면 체험".into();
    } else {
        // First: a second launch only brings up the running instance.
        builder = builder
            .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
                show_launcher(app)
            }))
            .plugin(tauri_plugin_autostart::init(
                MacosLauncher::LaunchAgent,
                Some(vec![AUTOSTART_ARG]),
            ))
            .plugin(tauri_plugin_global_shortcut::Builder::new().build());
    }
    if updates_enabled {
        builder = builder.plugin(tauri_plugin_updater::Builder::new().build());
    }
    builder
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(move |app| {
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);

            let handle = app.handle().clone();
            let (ctx, config_dir, first_run) = match mode {
                Launch::Preview { bundle, .. } => {
                    let dir = app.path().app_local_data_dir()?;
                    (Context::employee_preview(bundle, &dir)?, dir, true)
                }
                Launch::Installed(bundle) => {
                    let identifier = &app.config().identifier;
                    if identifier
                        != &bundle
                            .as_ref()
                            .map(|b| b.edition.identifier())
                            .unwrap_or_else(|| "com.euiyun.edwin".into())
                    {
                        return Err("설치 프로그램과 배포판 ID가 일치하지 않습니다".into());
                    }
                    let config_dir = app.path().app_config_dir()?;
                    let log_dir = app.path().app_log_dir()?.join("jobs");
                    let settings_path = config_dir.join("settings.json");
                    let first_run = !settings_path.exists();
                    let (mut settings, settings_problem) = Settings::load_checked(&settings_path);
                    if let Some(b) = &bundle {
                        b.edition.apply(&mut settings);
                    }
                    if first_run {
                        // Marks the first run as done.
                        let _ = settings.save(&settings_path);
                    }
                    let settings_ok = settings_problem.is_none();
                    if let Some(problem) = settings_problem {
                        let _ = handle
                            .notification()
                            .builder()
                            .title("Edwin")
                            .body(problem)
                            .show();
                    }
                    // Sign-ins made in Edwin's browser persist here.
                    let browser_profile = app.path().app_local_data_dir()?.join("browser-profile");
                    let mut ctx = Context::new(
                        settings,
                        Some(settings_path),
                        Arc::new(KeyringStore(identifier.clone())),
                        log_dir,
                    )
                    .with_browser_profile(browser_profile)
                    .with_skills_dir(config_dir.join("skills"))
                    .with_guides_dir(config_dir.join("guides"));
                    if let Some(bundle) = bundle {
                        ctx = ctx.with_bundle(bundle)?;
                    }
                    if !first_run && settings_ok {
                        let _ = ctx.migrate_key_origin();
                    }
                    (ctx, config_dir, first_run)
                }
            };
            let hotkey = ctx.settings().hotkey;
            let jobs = JobManager::new(
                Arc::new(ctx),
                Arc::new(TauriSink {
                    app: handle.clone(),
                }),
            );
            let usage = UsageLog::new(Some(config_dir.join("launcher-usage.json")));
            app.manage(AppState {
                updates: update::Updates::new(updates_enabled),
                jobs,
                recorder: Mutex::new(None),
                pinned: AtomicBool::new(false),
                focused_since_show: AtomicBool::new(false),
                show_on_load: AtomicBool::new(!std::env::args().any(|a| a == AUTOSTART_ARG)),
                hotkey: Mutex::new(None),
                repos: RepoIndex::new(usage.clone()),
                skills: SkillIndex::new(usage),
            });
            app.manage(Mutex::new(overlay::Overlay::default()));
            refresh_repos(&handle, std::time::Duration::ZERO);

            build_tray(&handle)?;
            if preview {
                // The Builder owns the write end. EOF also handles a Builder crash.
                std::thread::spawn(move || {
                    for line in std::io::stdin().lines() {
                        match line.as_deref() {
                            Ok("show") => show_launcher(&handle),
                            _ => break,
                        }
                    }
                    quit_app(&handle);
                });
                return Ok(());
            }
            if first_run && !cfg!(debug_assertions) {
                // Start with Windows by default; the user can turn it off in settings.
                let _ = handle.autolaunch().enable();
            }
            if let Err(e) = register_hotkey(&handle, &hotkey) {
                let _ = handle
                    .notification()
                    .builder()
                    .title("Edwin")
                    .body(format!(
                        "{e}. 트레이 아이콘에서 열어 설정에서 다른 단축키를 지정하세요."
                    ))
                    .show();
            }
            Ok(())
        })
        .on_page_load(|webview, payload| {
            if payload.event() == PageLoadEvent::Finished && webview.label() == "main" {
                let app = webview.app_handle();
                if app
                    .state::<AppState>()
                    .show_on_load
                    .swap(false, Ordering::SeqCst)
                {
                    show_launcher(app);
                }
            }
        })
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. } => {
                // Closing only hides: jobs keep running in the tray, overlays are reused.
                api.prevent_close();
                let _ = window.hide();
            }
            // Moved onto a monitor with another scale: size and place again.
            WindowEvent::ScaleFactorChanged { .. } if window.label() != "main" => {
                overlay::relayout(window.app_handle());
            }
            // The guide overlays never take part in the launcher's focus logic.
            _ if window.label() != "main" => {}
            WindowEvent::Focused(true) => {
                let app = window.app_handle();
                app.state::<AppState>()
                    .focused_since_show
                    .store(true, Ordering::SeqCst);
            }
            WindowEvent::Focused(false) => {
                let app = window.app_handle();
                let state = app.state::<AppState>();
                if state.jobs.context().settings().hide_on_blur
                    && state.focused_since_show.load(Ordering::SeqCst)
                    && !state.pinned.load(Ordering::SeqCst)
                {
                    let _ = window.hide();
                }
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            update::check_update,
            update::install_update,
            submit_request,
            launcher_search,
            launcher_open,
            refresh_skills,
            record_guide,
            stop_recording,
            save_recording,
            start_guide,
            list_jobs,
            respond,
            cancel_job,
            clear_finished,
            get_settings,
            save_settings,
            github_status,
            github_connect,
            github_disconnect,
            set_llm_key,
            llm_test,
            llm_models,
            open_browser,
            warm_browser,
            hide_window,
            fit_window,
            set_pinned,
            set_autostart,
            pick_folder,
            open_url,
            open_path,
            quit,
            overlay::desktop_guide_view,
            overlay::desktop_guide_event,
            overlay::desktop_guide_fit,
            overlay::desktop_guide_move,
            overlay::desktop_guide_copy,
            overlay::desktop_guide_refocus
        ])
        .run(context)
        .expect("Edwin을 시작할 수 없습니다");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_height_stays_on_screen() {
        assert_eq!(fit_height(420.4, 900.0), 420.0);
        assert_eq!(fit_height(2000.0, 900.0), 900.0);
        assert_eq!(fit_height(10.0, 900.0), MIN_HEIGHT);
        // A launcher dragged to the bottom edge still shows its input.
        assert_eq!(fit_height(420.0, 30.0), MIN_HEIGHT);
        assert_eq!(fit_height(f64::NAN, 900.0), MIN_HEIGHT);
        assert_eq!(fit_height(420.0, f64::INFINITY), 420.0);
    }

    /// A command left out of build.rs or the capabilities is refused at run time.
    #[test]
    fn each_command_is_granted_to_its_own_windows() {
        let src = include_str!("lib.rs");
        let list = &src[src.find("generate_handler![").unwrap()..];
        let list = &list["generate_handler![".len()..list.find(']').unwrap()];
        let build = include_str!("../build.rs");
        let main = include_str!("../capabilities/default.json");
        let guide = include_str!("../capabilities/guide.json");
        let cmds = list.split(',').map(str::trim).filter(|c| !c.is_empty());
        for cmd in cmds.filter_map(|c| c.rsplit("::").next()) {
            assert!(build.contains(&format!("\"{cmd}\"")), "{cmd}");
            let allow = format!("\"allow-{}\"", cmd.replace('_', "-"));
            let (own, other) = if cmd.starts_with("desktop_guide_") {
                (guide, main)
            } else {
                (main, guide)
            };
            assert!(own.contains(&allow) && !other.contains(&allow), "{cmd}");
        }
    }
}
