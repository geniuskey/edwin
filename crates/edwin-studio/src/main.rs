#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod employee;

use edwin_builder::{build, installer, verify, workspace as ws};
use serde_json::Value;
use std::{path::PathBuf, sync::Mutex};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

type Result<T> = std::result::Result<T, String>;
struct Studio {
    root: Mutex<PathBuf>,
    building: Mutex<()>,
}
impl Studio {
    fn root(&self) -> PathBuf {
        self.root.lock().unwrap().clone()
    }
}
fn error(e: impl std::fmt::Display) -> String {
    format!("{e:#}")
}

fn pick(app: &AppHandle, title: &str) -> Option<PathBuf> {
    app.dialog()
        .file()
        .set_title(title)
        .blocking_pick_folder()
        .and_then(|p| p.into_path().ok())
}

#[tauri::command(async)]
fn organizations(app: AppHandle, state: State<'_, Studio>, choose: bool) -> Result<Value> {
    let root = if choose {
        let Some(path) = pick(&app, "조직별 폴더가 들어 있는 상위 폴더 선택")
        else {
            return Ok(Value::Null);
        };
        path
    } else {
        state.root()
    };
    let list = ws::list(&root).map_err(error)?;
    *state.root.lock().unwrap() = root;
    Ok(list)
}

#[tauri::command(async)]
fn read_edition(state: State<'_, Studio>, id: String) -> Result<Value> {
    ws::read(&state.root(), &id).map_err(error)
}

#[tauri::command(async)]
fn create_edition(
    state: State<'_, Studio>,
    id: String,
    name: String,
    parent: Option<String>,
) -> Result<()> {
    ws::create(&state.root(), &id, &name, parent.as_deref()).map_err(error)
}

#[tauri::command(async)]
fn save_edition(
    state: State<'_, Studio>,
    id: String,
    original: String,
    config: Value,
) -> Result<()> {
    ws::save(&state.root(), &id, &original, &config).map_err(error)
}

#[tauri::command(async)]
fn preview(state: State<'_, Studio>, id: String, config: Value) -> Result<Value> {
    ws::preview(&state.root(), &id, &config).map_err(error)
}

#[tauri::command(async)]
fn import_skill(app: AppHandle, state: State<'_, Studio>, id: String) -> Result<Option<String>> {
    let root = state.root();
    pick(&app, "SKILL.md가 들어 있는 스킬 폴더 선택")
        .map(|from| ws::import(&root, &id, &from))
        .transpose()
        .map_err(error)
}

#[tauri::command(async)]
fn open_folder(app: AppHandle, state: State<'_, Studio>, id: Option<String>) -> Result<()> {
    let path = if let Some(id) = id {
        ws::edition_dir(&state.root(), &id).map_err(error)?
    } else {
        let dir = std::env::current_dir().map_err(error)?.join("dist");
        std::fs::create_dir_all(&dir).map_err(error)?;
        dir
    };
    app.opener()
        .open_path(path.to_string_lossy(), None::<&str>)
        .map_err(error)
}

#[tauri::command(async)]
fn produce(
    app: AppHandle,
    state: State<'_, Studio>,
    id: String,
    config: Value,
    offline: bool,
    check: bool,
    replace: bool,
) -> Result<String> {
    let _busy = state
        .building
        .try_lock()
        .map_err(|_| "빌드가 이미 진행 중입니다")?;
    let bundle = ws::resolve(&state.root(), &id, &config).map_err(error)?;
    let path = installer(&bundle);
    if check {
        verify(&bundle).map_err(error)?;
    } else {
        if !replace && path.exists() {
            return Err("같은 이름의 설치 파일이 생겼습니다. 다시 검증한 뒤 빌드하세요.".into());
        }
        build(&bundle, offline, |line| {
            let _ = app.emit("build-line", line);
        })
        .map_err(error)?;
    }
    Ok(path.display().to_string())
}

fn main() {
    if std::env::args_os().nth(1).as_deref() == Some(employee::ARG.as_ref()) {
        return employee::run_child();
    }
    // Find the toolchain relative to the builder, never in the selected content folder.
    let exe = std::env::current_exe().expect("빌더 경로");
    let repo = exe.ancestors().find(|dir| {
        dir.join("src-tauri/tauri.conf.json").is_file() && dir.join("crates/edwin-builder").is_dir()
    });
    if let Some(path) = repo {
        std::env::set_current_dir(path).expect("Edwin 저장소 경로");
    }
    let root = std::env::current_dir().unwrap().join("editions");
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            employee::sweep(&app.path().local_data_dir()?);
            Ok(())
        })
        .manage(employee::Preview::default())
        .manage(Studio {
            root: Mutex::new(root),
            building: Mutex::new(()),
        })
        .invoke_handler(tauri::generate_handler![
            organizations,
            read_edition,
            create_edition,
            save_edition,
            preview,
            employee::start_employee,
            employee::employee_status,
            employee::show_employee,
            employee::stop_employee,
            import_skill,
            open_folder,
            produce
        ])
        .build(tauri::generate_context!())
        .expect("Edwin Builder를 시작할 수 없습니다")
        .run(|app, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                employee::shutdown(app);
            }
        });
}
