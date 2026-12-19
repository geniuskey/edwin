//! A second copy of Builder hosts the real launcher. Only the resolved bundle
//! crosses the pipe. The child never needs the source folder or an installer.
use super::{Result, Studio, error, ws};
use edwin_core::edition::Bundle;
use serde_json::Value;
use std::{
    fs,
    io::{self, Write},
    path::Path,
    process::{ChildStdin, Command, Stdio},
    sync::Mutex,
    thread::{self, JoinHandle},
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager, State};

pub const ARG: &str = "--employee-preview";

#[derive(Default)]
pub struct Preview(Mutex<Option<Session>>);

struct Session {
    name: String,
    input: Option<ChildStdin>,
    waiter: JoinHandle<()>,
}

pub fn run_child() {
    let mut line = String::new();
    if io::stdin().read_line(&mut line).is_err() {
        std::process::exit(1);
    }
    let Ok((id, bundle)) = serde_json::from_str::<(String, Bundle)>(&line) else {
        std::process::exit(1);
    };
    edwin_app::run_employee_preview(bundle, id);
}

#[tauri::command(async)]
pub fn start_employee(
    app: AppHandle,
    state: State<'_, Studio>,
    preview: State<'_, Preview>,
    id: String,
    config: Value,
) -> Result<()> {
    let mut session = preview.0.lock().unwrap();
    if session.is_some() {
        return Err("실행 중인 직원 화면을 먼저 종료하세요.".into());
    }
    let bundle = ws::resolve(&state.root(), &id, &config).map_err(error)?;
    let name = bundle.edition.name.clone();
    let dir = tempfile::Builder::new()
        .prefix(edwin_app::PREVIEW_PREFIX)
        .tempdir_in(app.path().local_data_dir().map_err(error)?)
        .map_err(error)?;
    let identifier = dir.path().file_name().unwrap().to_string_lossy();
    let mut payload = serde_json::to_vec(&(identifier, bundle)).map_err(error)?;
    payload.push(b'\n');
    let mut cmd = Command::new(std::env::current_exe().map_err(error)?);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = cmd
        .arg(ARG)
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN")
        .env_remove("OPENAI_API_KEY")
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| format!("직원 화면을 시작할 수 없습니다. {e}"))?;
    let mut input = child.stdin.take().unwrap();
    if let Err(e) = input.write_all(&payload) {
        drop(input);
        let _ = child.wait();
        return Err(format!("직원 화면에 설정을 전달할 수 없습니다. {e}"));
    }
    let waiter = thread::spawn(move || {
        let status = child.wait();
        let result = cleanup(dir).err().or_else(|| match status {
            Ok(s) if s.success() => None,
            Ok(s) => Some(format!("직원 화면이 예기치 않게 종료되었습니다. {s}")),
            Err(e) => Some(error(e)),
        });
        app.state::<Preview>().0.lock().unwrap().take();
        let _ = app.emit("employee-ended", result);
    });
    *session = Some(Session {
        name,
        input: Some(input),
        waiter,
    });
    Ok(())
}

// WebView2 may still have files open briefly after the last window exits.
fn cleanup(dir: tempfile::TempDir) -> Result<()> {
    for _ in 0..20 {
        match fs::remove_dir_all(dir.path()) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(_) => thread::sleep(Duration::from_millis(150)),
        }
    }
    let path = dir.path().display().to_string();
    dir.close()
        .map_err(|e| format!("체험 폴더를 정리하지 못했습니다. {path} ({e})"))
}

// A killed Builder leaves its profile behind. A folder still open in another
// preview cannot be renamed, so only abandoned ones are removed. Renaming
// happens before any new preview can start; deletion may take longer.
pub fn sweep(root: &Path) -> JoinHandle<()> {
    let mut stale = vec![];
    for item in fs::read_dir(root).into_iter().flatten().flatten() {
        let name = item.file_name().to_string_lossy().into_owned();
        if !name.starts_with(edwin_app::PREVIEW_PREFIX)
            || !item.file_type().is_ok_and(|t| t.is_dir())
        {
            continue;
        }
        if name.ends_with(".stale") {
            stale.push(item.path());
        } else {
            let to = root.join(format!("{name}.stale"));
            if fs::rename(item.path(), &to).is_ok() {
                stale.push(to);
            }
        }
    }
    thread::spawn(move || {
        for dir in stale {
            let _ = fs::remove_dir_all(dir);
        }
    })
}

#[tauri::command]
pub fn employee_status(preview: State<'_, Preview>) -> Option<(String, bool)> {
    preview
        .0
        .lock()
        .unwrap()
        .as_ref()
        .map(|s| (s.name.clone(), s.input.is_some()))
}

#[tauri::command]
pub fn show_employee(preview: State<'_, Preview>) -> Result<()> {
    let mut session = preview.0.lock().unwrap();
    let input = session
        .as_mut()
        .and_then(|s| s.input.as_mut())
        .ok_or("직원 화면이 종료되었습니다.")?;
    writeln!(input, "show").map_err(error)
}

#[tauri::command]
pub fn stop_employee(preview: State<'_, Preview>) {
    if let Some(session) = preview.0.lock().unwrap().as_mut() {
        session.input.take();
    }
}

pub fn shutdown(app: &AppHandle) {
    let session = app.state::<Preview>().0.lock().unwrap().take();
    if let Some(session) = session {
        drop(session.input);
        let _ = session.waiter.join();
    }
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    #[test]
    fn sweep_keeps_open_previews() {
        let root = tempfile::tempdir().unwrap();
        let prefix = edwin_app::PREVIEW_PREFIX;
        for name in ["busy", "left", "half.stale"] {
            std::fs::create_dir_all(root.path().join(format!("{prefix}{name}/EBWebView"))).unwrap();
            std::fs::write(
                root.path().join(format!("{prefix}{name}/EBWebView/lock")),
                "",
            )
            .unwrap();
        }
        std::fs::create_dir(root.path().join("other")).unwrap();
        let _open =
            std::fs::File::open(root.path().join(format!("{prefix}busy/EBWebView/lock"))).unwrap();
        super::sweep(root.path()).join().unwrap();
        let mut left: Vec<_> = std::fs::read_dir(root.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(left, [format!("{prefix}busy"), "other".into()]);
    }
}
