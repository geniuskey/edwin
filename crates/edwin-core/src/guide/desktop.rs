//! Desktop guides on Windows: find windows and controls (UI Automation),
//! check processes, PATH and saved environment variables, and open the
//! programs a guide names. Everything here blocks; call it from
//! `spawn_blocking`.

use super::{Condition, EnvCheck, GuideStep, Target, Targets, WindowSel};
use crate::model::ScreenRect;
use regex::Regex;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, PoisonError};

const POWERSHELL: &str = r"WindowsPowerShell\v1.0\powershell.exe";

/// Programs a guide may open with `open`: name, button label, file, arguments.
/// Guides are data, so they cannot start anything else. Files are opened
/// from the Windows folders they ship in, never looked up on PATH.
pub const LAUNCHERS: &[(&str, &str, &str, &str)] = &[
    ("terminal", "터미널 열어 주기", "wt.exe", ""),
    ("powershell", "PowerShell 열어 주기", POWERSHELL, ""),
    (
        "env-vars",
        "환경 변수 창 열어 주기",
        "rundll32.exe",
        "sysdm.cpl,EditEnvironmentVariables",
    ),
    (
        "system-properties",
        "시스템 속성 열어 주기",
        "SystemPropertiesAdvanced.exe",
        "",
    ),
    (
        "disk-management",
        "디스크 관리 열어 주기",
        "diskmgmt.msc",
        "",
    ),
    ("device-manager", "장치 관리자 열어 주기", "devmgmt.msc", ""),
    ("services", "서비스 열어 주기", "services.msc", ""),
    ("task-manager", "작업 관리자 열어 주기", "taskmgr.exe", ""),
    ("explorer", "파일 탐색기 열어 주기", "explorer.exe", ""),
    ("control-panel", "제어판 열어 주기", "control.exe", ""),
];

/// `(label, file, arguments)` for an `open` value: a name from
/// [`LAUNCHERS`] or an `ms-settings:` page.
pub fn launcher(name: &str) -> Option<(&'static str, String, &'static str)> {
    if let Some(page) = name.strip_prefix("ms-settings:") {
        return page
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            .then(|| ("설정 열어 주기", name.to_string(), ""));
    }
    LAUNCHERS
        .iter()
        .find(|l| l.0 == name)
        .map(|l| (l.1, l.2.to_string(), l.3))
}

/// UI Automation control type ids by the names guides use.
pub fn control_type_id(name: &str) -> Option<i32> {
    Some(match name.to_ascii_lowercase().as_str() {
        "button" => 50000,
        "checkbox" => 50002,
        "combobox" => 50003,
        "edit" => 50004,
        "hyperlink" => 50005,
        "listitem" => 50007,
        "list" => 50008,
        "menu" => 50009,
        "menuitem" => 50011,
        "radiobutton" => 50013,
        "tab" => 50018,
        "tabitem" => 50019,
        "text" => 50020,
        "tree" => 50023,
        "treeitem" => 50024,
        "group" => 50026,
        "dataitem" => 50029,
        "document" => 50030,
        "window" => 50032,
        "pane" => 50033,
        _ => return None,
    })
}

/// What a step looks like on the screen now.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Probe {
    pub done: bool,
    pub skip: bool,
    pub highlight: Option<ScreenRect>,
    /// The window in front, unless it is Edwin's own.
    pub front: Option<ScreenRect>,
}

fn same_program(name: &str, wanted: &str) -> bool {
    let strip = |s: &str| {
        let s = s.trim();
        s.strip_suffix(".exe")
            .or_else(|| s.strip_suffix(".EXE"))
            .unwrap_or(s)
            .to_ascii_lowercase()
    };
    strip(name) == strip(wanted)
}

/// A guide's case-insensitive pattern, compiled once: checks run several
/// times a second.
fn pattern(p: &str) -> Option<Regex> {
    static CACHE: LazyLock<Mutex<HashMap<String, Option<Regex>>>> = LazyLock::new(Default::default);
    let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(r) = cache.get(p) {
        return r.clone();
    }
    let r = regex::RegexBuilder::new(p)
        .case_insensitive(true)
        .build()
        .ok();
    cache.insert(p.to_string(), r.clone());
    r
}

/// A shown top-level window.
#[derive(Debug, Clone)]
pub struct Win {
    pub hwnd: isize,
    pub pid: u32,
    pub process: String,
    pub class: String,
    pub title: String,
    pub rect: ScreenRect,
}

impl WindowSel {
    fn matches(&self, w: &Win) -> bool {
        self.process
            .as_deref()
            .is_none_or(|p| same_program(&w.process, p))
            && self.class.as_deref().is_none_or(|c| w.class == c)
            && self
                .title
                .as_deref()
                .is_none_or(|t| pattern(t).is_some_and(|r| r.is_match(&w.title)))
    }
}

/// The desktop as one check sees it; slow parts are read on first use.
pub trait Desktop {
    /// Shown windows, front to back.
    fn windows(&mut self) -> &[Win];
    fn foreground(&mut self) -> Option<Win>;
    fn processes(&mut self) -> &[String];
    fn on_path(&mut self, program: &str) -> bool;
    fn env(&mut self, name: &str) -> Vec<String>;
    fn file_exists(&mut self, path: &str) -> bool;
    /// A control in `window` matching `t`.
    fn element(&mut self, window: &Win, t: &Target) -> Option<ScreenRect>;
}

/// The first shown target: a window, or a control in one.
pub fn find(d: &mut dyn Desktop, targets: &Targets) -> Option<ScreenRect> {
    for t in targets.list() {
        let Some(sel) = &t.window else { continue };
        let wins: Vec<Win> = d
            .windows()
            .iter()
            .filter(|w| sel.matches(w))
            .cloned()
            .collect();
        let control = t.automation_id.is_some() || t.control_type.is_some() || t.name.is_some();
        for w in wins {
            if !control {
                return Some(w.rect);
            }
            if let Some(r) = d.element(&w, t) {
                return Some(r);
            }
        }
    }
    None
}

pub fn holds(d: &mut dyn Desktop, c: &Condition) -> bool {
    if let Some(sel) = &c.active
        && !d.foreground().is_some_and(|w| sel.matches(&w))
    {
        return false;
    }
    if let Some(sel) = &c.window
        && !d.windows().iter().any(|w| sel.matches(w))
    {
        return false;
    }
    if let Some(t) = &c.element
        && find(d, t).is_none()
    {
        return false;
    }
    if let Some(p) = &c.process
        && !d.processes().iter().any(|x| same_program(x, p))
    {
        return false;
    }
    if let Some(p) = &c.on_path
        && !d.on_path(p)
    {
        return false;
    }
    if let Some(EnvCheck { name, contains }) = &c.env {
        let values = d.env(name);
        let ok = match contains {
            None => !values.is_empty(),
            Some(part) => {
                let part = part.to_lowercase();
                values.iter().any(|v| v.to_lowercase().contains(&part))
            }
        };
        if !ok {
            return false;
        }
    }
    if let Some(f) = &c.file
        && !d.file_exists(f)
    {
        return false;
    }
    if !c.any.is_empty() && !c.any.iter().any(|x| holds(d, x)) {
        return false;
    }
    if let Some(n) = &c.not
        && holds(d, n)
    {
        return false;
    }
    true
}

/// Check `step` against `d`; `own_pid` is Edwin's process, whose windows
/// (the guide's own bubble) never count as the window in front.
pub fn probe_with(d: &mut dyn Desktop, step: &GuideStep, check_skip: bool, own_pid: u32) -> Probe {
    Probe {
        done: step.done.as_ref().is_some_and(|c| holds(d, c)),
        skip: check_skip && step.skip.as_ref().is_some_and(|c| holds(d, c)),
        highlight: step.target.as_ref().and_then(|t| find(d, t)),
        front: d
            .foreground()
            .filter(|w| w.pid != own_pid && !matches!(w.class.as_str(), "Progman" | "WorkerW"))
            .map(|w| w.rect),
    }
}

#[cfg(windows)]
pub use win::{launch, probe};

#[cfg(not(windows))]
pub fn probe(_step: &GuideStep, _check_skip: bool) -> Probe {
    Probe::default()
}

#[cfg(not(windows))]
pub fn launch(_name: &str) -> Result<(), String> {
    Err("데스크톱 가이드는 Windows에서만 쓸 수 있습니다".into())
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::cell::RefCell;
    use std::path::{Path, PathBuf};
    use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT};
    use windows::Win32::Graphics::Dwm::{
        DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
    };
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
        COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
    };
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ,
        RegGetValueW,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    use windows::Win32::System::Variant::VARIANT;
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationCondition, IUIAutomationElement,
        PropertyConditionFlags, PropertyConditionFlags_IgnoreCase,
        PropertyConditionFlags_MatchSubstring, TreeScope_Subtree, UIA_AutomationIdPropertyId,
        UIA_BoundingRectanglePropertyId, UIA_ControlTypePropertyId, UIA_IsOffscreenPropertyId,
        UIA_NamePropertyId,
    };
    use windows::Win32::UI::Shell::{
        FOLDERID_LocalAppData, FOLDERID_System, FOLDERID_Windows, KF_FLAG_DEFAULT,
        SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, SHGetKnownFolderPath,
        ShellExecuteExW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClassNameW, GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId,
        IsIconic, IsWindowVisible, SW_SHOWNORMAL,
    };
    use windows::core::{BOOL, GUID, HSTRING, PCWSTR, w};

    thread_local! {
        static UIA: RefCell<Option<IUIAutomation>> = const { RefCell::new(None) };
    }

    fn automation() -> Option<IUIAutomation> {
        UIA.with(|u| {
            let mut u = u.borrow_mut();
            if u.is_none() {
                unsafe {
                    // S_FALSE or RPC_E_CHANGED_MODE: COM is usable either way.
                    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                    *u = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok();
                }
            }
            u.clone()
        })
    }

    fn to_rect(r: RECT) -> ScreenRect {
        ScreenRect {
            x: r.left,
            y: r.top,
            w: r.right - r.left,
            h: r.bottom - r.top,
        }
    }

    fn wide_to_string(buf: &[u16]) -> String {
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end])
    }

    fn process_name(pid: u32, cache: &mut HashMap<u32, String>) -> String {
        cache
            .entry(pid)
            .or_insert_with(|| unsafe {
                let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
                    return String::new();
                };
                let mut buf = [0u16; 1024];
                let mut len = buf.len() as u32;
                let ok = QueryFullProcessImageNameW(
                    h,
                    PROCESS_NAME_WIN32,
                    windows::core::PWSTR(buf.as_mut_ptr()),
                    &mut len,
                )
                .is_ok();
                let _ = CloseHandle(h);
                if !ok {
                    return String::new();
                }
                let path = String::from_utf16_lossy(&buf[..len as usize]);
                path.rsplit('\\').next().unwrap_or_default().to_string()
            })
            .clone()
    }

    fn describe(hwnd: HWND, names: &mut HashMap<u32, String>) -> Option<Win> {
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                return None;
            }
            let mut cloaked = 0u32;
            if DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                (&raw mut cloaked).cast(),
                size_of::<u32>() as u32,
            )
            .is_ok()
                && cloaked != 0
            {
                return None;
            }
            let mut r = RECT::default();
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                (&raw mut r).cast(),
                size_of::<RECT>() as u32,
            )
            .ok()?;
            let rect = to_rect(r);
            if rect.w <= 0 || rect.h <= 0 {
                return None;
            }
            let mut class = [0u16; 256];
            let n = GetClassNameW(hwnd, &mut class);
            let mut title = [0u16; 512];
            let t = GetWindowTextW(hwnd, &mut title);
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            Some(Win {
                hwnd: hwnd.0 as isize,
                pid,
                process: process_name(pid, names),
                class: String::from_utf16_lossy(&class[..n.max(0) as usize]),
                title: String::from_utf16_lossy(&title[..t.max(0) as usize]),
                rect,
            })
        }
    }

    unsafe extern "system" fn collect(hwnd: HWND, out: LPARAM) -> BOOL {
        let v = unsafe { &mut *(out.0 as *mut Vec<HWND>) };
        v.push(hwnd);
        true.into()
    }

    fn reg_string(root: HKEY, key: PCWSTR, name: &str) -> Option<String> {
        let name = HSTRING::from(name);
        let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ;
        let mut size = 0u32;
        unsafe {
            RegGetValueW(root, key, &name, flags, None, None, Some(&mut size))
                .ok()
                .ok()?;
            let mut buf = vec![0u16; size as usize / 2 + 1];
            size = (buf.len() * 2) as u32;
            RegGetValueW(
                root,
                key,
                &name,
                flags,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut size),
            )
            .ok()
            .ok()?;
            Some(wide_to_string(&buf))
        }
    }

    const USER_ENV: PCWSTR = w!("Environment");
    const MACHINE_ENV: PCWSTR = w!(r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment");

    fn expand(s: &str) -> String {
        let src = HSTRING::from(s);
        let mut buf = vec![0u16; 4096];
        let n = unsafe { ExpandEnvironmentStringsW(&src, Some(&mut buf)) } as usize;
        if n == 0 || n > buf.len() {
            return s.to_string();
        }
        wide_to_string(&buf)
    }

    #[derive(Default)]
    pub struct LiveDesktop {
        names: HashMap<u32, String>,
        windows: Option<Vec<Win>>,
        processes: Option<Vec<String>>,
        path: Option<Vec<std::path::PathBuf>>,
    }

    impl LiveDesktop {
        fn path_dirs(&mut self) -> &[std::path::PathBuf] {
            self.path.get_or_insert_with(|| {
                let mut dirs = vec![];
                let mut parts = vec![];
                parts.extend(reg_string(HKEY_LOCAL_MACHINE, MACHINE_ENV, "Path"));
                parts.extend(reg_string(HKEY_CURRENT_USER, USER_ENV, "Path"));
                parts.extend(std::env::var("PATH").ok());
                for p in parts.iter().flat_map(|p| p.split(';')) {
                    let p = p.trim();
                    if !p.is_empty() {
                        dirs.push(std::path::PathBuf::from(expand(p)));
                    }
                }
                dirs
            })
        }
    }

    impl Desktop for LiveDesktop {
        fn windows(&mut self) -> &[Win] {
            if self.windows.is_none() {
                let mut hwnds: Vec<HWND> = vec![];
                unsafe {
                    let _ = EnumWindows(Some(collect), LPARAM(&raw mut hwnds as isize));
                }
                let names = &mut self.names;
                self.windows = Some(
                    hwnds
                        .into_iter()
                        .filter_map(|h| describe(h, names))
                        .collect(),
                );
            }
            self.windows.as_deref().unwrap_or_default()
        }

        fn foreground(&mut self) -> Option<Win> {
            let h = unsafe { GetForegroundWindow() };
            (!h.is_invalid())
                .then(|| describe(h, &mut self.names))
                .flatten()
        }

        fn processes(&mut self) -> &[String] {
            self.processes.get_or_insert_with(|| {
                let mut out = vec![];
                unsafe {
                    let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
                        return out;
                    };
                    let mut e = PROCESSENTRY32W {
                        dwSize: size_of::<PROCESSENTRY32W>() as u32,
                        ..Default::default()
                    };
                    let mut more = Process32FirstW(snap, &mut e).is_ok();
                    while more {
                        out.push(wide_to_string(&e.szExeFile));
                        more = Process32NextW(snap, &mut e).is_ok();
                    }
                    let _ = CloseHandle(snap);
                }
                out
            })
        }

        fn on_path(&mut self, program: &str) -> bool {
            let exts: Vec<String> = std::env::var("PATHEXT")
                .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into())
                .split(';')
                .filter(|e| !e.is_empty())
                .map(str::to_string)
                .collect();
            let program = program.trim();
            let has_ext = exts.iter().any(|e| {
                program
                    .to_ascii_lowercase()
                    .ends_with(&e.to_ascii_lowercase())
            });
            self.path_dirs().iter().any(|d| {
                (has_ext && d.join(program).is_file())
                    || exts
                        .iter()
                        .any(|e| d.join(format!("{program}{e}")).is_file())
            })
        }

        fn env(&mut self, name: &str) -> Vec<String> {
            [
                (HKEY_CURRENT_USER, USER_ENV),
                (HKEY_LOCAL_MACHINE, MACHINE_ENV),
            ]
            .into_iter()
            .filter_map(|(root, key)| reg_string(root, key, name))
            .filter(|v| !v.trim().is_empty())
            .collect()
        }

        fn file_exists(&mut self, path: &str) -> bool {
            use std::path::{Component, Prefix};
            let path = expand(path);
            let path = std::path::Path::new(&path);
            let local = matches!(
                path.components().next(),
                Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
            );
            local && path.exists()
        }

        fn element(&mut self, window: &Win, t: &Target) -> Option<ScreenRect> {
            let uia = automation()?;
            let name = match &t.name {
                Some(n) => Some(pattern(n)?),
                None => None,
            };
            unsafe {
                let root = uia
                    .ElementFromHandle(HWND(window.hwnd as *mut core::ffi::c_void))
                    .ok()?;
                let mut cond: IUIAutomationCondition = uia.CreateTrueCondition().ok()?;
                if let Some(id) = &t.automation_id {
                    let c = uia
                        .CreatePropertyCondition(
                            UIA_AutomationIdPropertyId,
                            &VARIANT::from(id.as_str()),
                        )
                        .ok()?;
                    cond = uia.CreateAndCondition(&cond, &c).ok()?;
                }
                if let Some(ty) = t.control_type.as_deref().and_then(control_type_id) {
                    let c = uia
                        .CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(ty))
                        .ok()?;
                    cond = uia.CreateAndCondition(&cond, &c).ok()?;
                }
                // A plain name is matched inside UI Automation (Windows 10
                // 1809 and later), not one element at a time.
                let named = t
                    .name
                    .as_deref()
                    .filter(|n| regex::escape(n) == *n)
                    .and_then(|n| {
                        let flags = PropertyConditionFlags(
                            PropertyConditionFlags_IgnoreCase.0
                                | PropertyConditionFlags_MatchSubstring.0,
                        );
                        let c = uia
                            .CreatePropertyConditionEx(UIA_NamePropertyId, &VARIANT::from(n), flags)
                            .ok()?;
                        uia.CreateAndCondition(&cond, &c).ok()
                    });
                // Read what the check needs in the same cross-process call.
                let cache = uia.CreateCacheRequest().ok()?;
                for p in [
                    UIA_IsOffscreenPropertyId,
                    UIA_BoundingRectanglePropertyId,
                    UIA_NamePropertyId,
                ] {
                    cache.AddProperty(p).ok()?;
                }
                let shown = |e: &IUIAutomationElement| -> Option<ScreenRect> {
                    if e.CachedIsOffscreen().is_ok_and(|o| o.as_bool()) {
                        return None;
                    }
                    if let Some(re) = &name
                        && !e.CachedName().is_ok_and(|n| re.is_match(&n.to_string()))
                    {
                        return None;
                    }
                    let r = to_rect(e.CachedBoundingRectangle().ok()?);
                    (r.w > 0 && r.h > 0).then_some(r)
                };
                let all = named
                    .and_then(|c| root.FindAllBuildCache(TreeScope_Subtree, &c, &cache).ok())
                    .or_else(|| {
                        root.FindAllBuildCache(TreeScope_Subtree, &cond, &cache)
                            .ok()
                    })?;
                for i in 0..all.Length().unwrap_or(0) {
                    if let Ok(e) = all.GetElement(i)
                        && let Some(r) = shown(&e)
                    {
                        return Some(r);
                    }
                }
                None
            }
        }
    }

    pub fn probe(step: &GuideStep, check_skip: bool) -> Probe {
        probe_with(
            &mut LiveDesktop::default(),
            step,
            check_skip,
            std::process::id(),
        )
    }

    fn known_folder(id: &GUID) -> Option<PathBuf> {
        unsafe {
            let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
            let path = p.to_string().ok().map(PathBuf::from);
            CoTaskMemFree(Some(p.0 as *const _));
            path
        }
    }

    /// `file` in the Windows folder it ships in.
    fn program_path(file: &str) -> Option<PathBuf> {
        let dir = match file {
            "wt.exe" => known_folder(&FOLDERID_LocalAppData)?.join(r"Microsoft\WindowsApps"),
            "explorer.exe" => known_folder(&FOLDERID_Windows)?,
            _ => known_folder(&FOLDERID_System)?,
        };
        let path = dir.join(file);
        // wt.exe is an app execution alias: only the link itself can be read.
        std::fs::symlink_metadata(&path).is_ok().then_some(path)
    }

    fn shell_open(file: &Path, args: &str) -> bool {
        let file = HSTRING::from(file);
        let args = HSTRING::from(args);
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            // The thread ends right after: finish any DDE hand-off first.
            fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            lpVerb: w!("open"),
            lpFile: PCWSTR(file.as_ptr()),
            lpParameters: PCWSTR(args.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        unsafe { ShellExecuteExW(&mut info).is_ok() }
    }

    pub fn launch(name: &str) -> Result<(), String> {
        let (_, file, args) = launcher(name).ok_or_else(|| format!("열 수 없는 대상: {name}"))?;
        let mut tries = vec![];
        if file.starts_with("ms-settings:") {
            tries.push((PathBuf::from(file), args));
        } else {
            tries.extend(program_path(&file).map(|p| (p, args)));
        }
        if name == "terminal" {
            // Windows 10 and locked-down PCs may lack Windows Terminal.
            tries.extend(program_path(POWERSHELL).map(|p| (p, "")));
        }
        // ShellExecute needs a single-threaded apartment; a blocking-pool
        // thread may already be in the multithreaded one.
        let opened = std::thread::spawn(move || unsafe {
            let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
            let ok = tries.iter().any(|(file, args)| shell_open(file, args));
            if com.is_ok() {
                CoUninitialize();
            }
            ok
        })
        .join()
        .unwrap_or(false);
        if opened {
            Ok(())
        } else {
            Err(format!("{name}을(를) 열지 못했습니다"))
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn launchers_resolve_in_windows_folders() {
            for (name, _, file, _) in LAUNCHERS {
                if *name != "terminal" {
                    let path = program_path(file).unwrap_or_else(|| panic!("{file}"));
                    assert!(path.is_absolute());
                }
            }
            assert!(program_path("notepad.exe").is_some());
            assert!(program_path("no-such-program.exe").is_none());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake {
        windows: Vec<Win>,
        front: usize,
        processes: Vec<String>,
        path: Vec<&'static str>,
    }

    impl Desktop for Fake {
        fn windows(&mut self) -> &[Win] {
            &self.windows
        }
        fn foreground(&mut self) -> Option<Win> {
            self.windows.get(self.front).cloned()
        }
        fn processes(&mut self) -> &[String] {
            &self.processes
        }
        fn on_path(&mut self, program: &str) -> bool {
            self.path.contains(&program)
        }
        fn env(&mut self, name: &str) -> Vec<String> {
            if name == "JAVA_HOME" {
                vec![r"C:\Java\jdk-21".into()]
            } else {
                vec![]
            }
        }
        fn file_exists(&mut self, _path: &str) -> bool {
            false
        }
        fn element(&mut self, w: &Win, t: &Target) -> Option<ScreenRect> {
            (w.class == "Shell_TrayWnd" && t.automation_id.as_deref() == Some("StartButton"))
                .then_some(ScreenRect {
                    x: 10,
                    y: 1000,
                    w: 40,
                    h: 40,
                })
        }
    }

    fn win(process: &str, class: &str, pid: u32) -> Win {
        Win {
            hwnd: 1,
            pid,
            process: process.into(),
            class: class.into(),
            title: "Windows PowerShell".into(),
            rect: ScreenRect {
                x: 0,
                y: 0,
                w: 800,
                h: 600,
            },
        }
    }

    fn fake() -> Fake {
        Fake {
            windows: vec![
                win("WindowsTerminal.exe", "CASCADIA_HOSTING_WINDOW_CLASS", 7),
                win("explorer.exe", "Shell_TrayWnd", 8),
            ],
            front: 0,
            processes: vec!["opencode.exe".into()],
            path: vec!["node"],
        }
    }

    fn cond(json: &str) -> Condition {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn evaluates_desktop_conditions() {
        let d = &mut fake();
        assert!(holds(
            d,
            &cond(r#"{"active":{"process":"windowsterminal"}}"#)
        ));
        assert!(!holds(d, &cond(r#"{"active":{"class":"Shell_TrayWnd"}}"#)));
        assert!(holds(d, &cond(r#"{"window":{"title":"powershell$"}}"#)));
        assert!(holds(d, &cond(r#"{"process":"OpenCode"}"#)));
        assert!(holds(d, &cond(r#"{"onPath":"node"}"#)));
        assert!(!holds(d, &cond(r#"{"onPath":"opencode"}"#)));
        assert!(holds(
            d,
            &cond(r#"{"env":{"name":"JAVA_HOME","contains":"JDK"}}"#)
        ));
        assert!(!holds(d, &cond(r#"{"env":{"name":"GOPATH"}}"#)));
        assert!(holds(
            d,
            &cond(r#"{"any":[{"onPath":"opencode"},{"not":{"file":"x"}}]}"#)
        ));
        assert!(holds(
            d,
            &cond(
                r#"{"element":[{"window":{"class":"Nope"}},{"window":{"class":"Shell_TrayWnd"},"automationId":"StartButton"}]}"#
            )
        ));
    }

    #[test]
    fn probes_highlight_and_front_window() {
        let step: GuideStep = serde_json::from_str(
            r#"{"title":"t","target":{"window":{"class":"Shell_TrayWnd"},"automationId":"StartButton"},
                "done":{"active":{"process":"StartMenuExperienceHost"}}}"#,
        )
        .unwrap();
        let p = probe_with(&mut fake(), &step, true, 1);
        assert_eq!(
            p.highlight,
            Some(ScreenRect {
                x: 10,
                y: 1000,
                w: 40,
                h: 40
            })
        );
        assert!(!p.done && !p.skip);
        assert_eq!(p.front.map(|r| r.w), Some(800));
        // Edwin's own window in front is not "the window in use".
        assert_eq!(probe_with(&mut fake(), &step, true, 7).front, None);
    }

    #[test]
    fn launchers_are_a_fixed_list() {
        assert!(launcher("terminal").is_some());
        assert!(launcher("ms-settings:about").is_some());
        assert!(launcher("ms-settings:about&x").is_none());
        assert!(launcher("cmd.exe /c del").is_none());
    }

    #[test]
    fn patterns_ignore_case_and_skip_bad_ones() {
        assert!(pattern("^powershell$").unwrap().is_match("PowerShell"));
        assert!(pattern("^powershell$").unwrap().is_match("powershell"));
        assert!(pattern("(").is_none());
        assert!(pattern("(").is_none());
    }
}
