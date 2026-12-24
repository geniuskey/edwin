//! Executor for the Claude API browser toolset (`browser_toolset_20260801`):
//! drives Edge or Chrome over the DevTools Protocol in a profile of Edwin's
//! own, so the user's everyday browser is never touched.

pub mod cdp;
pub mod keys;
pub mod recorder;
pub mod tools;

use anyhow::{Context as _, Result, anyhow, bail};
use base64::Engine as _;
use cdp::Cdp;
use regex::Regex;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;
use tokio::process::Child;

const PAGE_JS: &str = include_str!("page.js");
/// Longest edge of images returned to Claude; coordinates are in this space.
pub const MAX_IMAGE: f64 = 1280.0;
const WINDOW: (u32, u32) = (1280, 900);

/// Members Edwin implements. The four optional ones stay disabled.
pub const DISABLED_MEMBERS: &[&str] = &[
    "javascript_exec",
    "file_upload",
    "read_console",
    "read_network",
];
const TAB_MANAGEMENT: &[&str] = &["new_tab", "list_tabs", "switch_tab", "close_tab"];

// ---------------------------------------------------------------------------
// Finding and launching the browser

/// `preference`: "auto", "edge", "chrome" or a path to the executable.
pub fn find_executable(preference: &str) -> Option<PathBuf> {
    let pref = preference.trim();
    if !pref.is_empty() && !["auto", "edge", "chrome"].contains(&pref) {
        let p = PathBuf::from(pref);
        return p.exists().then_some(p);
    }
    let mut edge = Vec::new();
    let mut chrome = Vec::new();
    if cfg!(windows) {
        for var in ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"] {
            if let Some(base) = std::env::var_os(var).map(PathBuf::from) {
                edge.push(base.join(r"Microsoft\Edge\Application\msedge.exe"));
                chrome.push(base.join(r"Google\Chrome\Application\chrome.exe"));
            }
        }
    } else if cfg!(target_os = "macos") {
        edge.push(PathBuf::from(
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
        ));
        chrome.push(PathBuf::from(
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        ));
    } else {
        for p in [
            "/usr/bin/google-chrome",
            "/usr/bin/chromium",
            "/usr/bin/chromium-browser",
        ] {
            chrome.push(PathBuf::from(p));
        }
        edge.push(PathBuf::from("/usr/bin/microsoft-edge"));
    }
    // Edge ships with Windows; elsewhere Chrome is the likelier one.
    let order: Vec<PathBuf> = match pref {
        "edge" => edge,
        "chrome" => chrome,
        _ if cfg!(windows) => edge.into_iter().chain(chrome).collect(),
        _ => chrome.into_iter().chain(edge).collect(),
    };
    order.into_iter().find(|p| p.exists())
}

/// Proxy flags from the Windows Internet Settings, given explicitly so the
/// browser skips proxy auto-detection (WPAD), which holds a new profile's
/// first navigation for 20-30 seconds.
fn proxy_args() -> Vec<String> {
    if !cfg!(windows) {
        return vec![];
    }
    let mut cmd = std::process::Command::new("reg");
    cmd.args([
        "query",
        r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings",
    ]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let Ok(out) = cmd.output() else {
        return vec![];
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let value = |name: &str| {
        text.lines().find_map(|l| {
            let mut parts = l.split_whitespace();
            (parts.next()? == name).then(|| parts.nth(1).unwrap_or_default().trim().to_string())
        })
    };
    if let Some(pac) = value("AutoConfigURL").filter(|v| !v.is_empty()) {
        return vec![format!("--proxy-pac-url={pac}")];
    }
    if value("ProxyEnable").as_deref() == Some("0x1")
        && let Some(server) = value("ProxyServer").filter(|v| !v.is_empty())
    {
        let mut args = vec![format!("--proxy-server={server}")];
        if let Some(bypass) = value("ProxyOverride").filter(|v| !v.is_empty()) {
            args.push(format!("--proxy-bypass-list={bypass}"));
        }
        return args;
    }
    vec!["--no-proxy-server".into()]
}

#[cfg(windows)]
mod foreground {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_MOVE, MOUSEINPUT, SendInput,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GW_OWNER, GetClassNameW, GetForegroundWindow, GetWindow, GetWindowTextW,
        GetWindowThreadProcessId, IsIconic, IsWindowVisible, SW_RESTORE, SetForegroundWindow,
        ShowWindow,
    };
    use windows_sys::core::BOOL;

    use std::collections::HashSet;
    use std::ffi::c_void;
    use std::sync::{Mutex, OnceLock};
    use windows_sys::Win32::Foundation::PROPERTYKEY;
    use windows_sys::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
    use windows_sys::Win32::UI::Shell::ExtractIconExW;
    use windows_sys::Win32::UI::Shell::PropertiesSystem::SHGetPropertyStoreForWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        HICON, ICON_BIG, ICON_SMALL, SendMessageW, WM_SETICON,
    };
    use windows_sys::core::{GUID, HRESULT};

    const APP_ID: &str = "Edwin.Browser";
    const APP_NAME: &str = "Edwin";

    fn text(h: HWND, class: bool) -> String {
        let mut buf = [0u16; 512];
        let n = unsafe {
            if class {
                GetClassNameW(h, buf.as_mut_ptr(), buf.len() as i32)
            } else {
                GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32)
            }
        };
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }

    struct Search {
        pid: u32,
        found: Vec<(HWND, String)>,
    }

    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> BOOL {
        let s = unsafe { &mut *(l as *mut Search) };
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(h, &mut pid) };
        if pid != s.pid
            || unsafe { IsWindowVisible(h) } == 0
            || !unsafe { GetWindow(h, GW_OWNER) }.is_null()
            || text(h, true) != "Chrome_WidgetWin_1"
        {
            return 1;
        }
        let title = text(h, false);
        if !title.is_empty() {
            s.found.push((h, title));
        }
        1
    }

    /// The browser's visible top-level windows, with their titles.
    fn windows(pid: u32) -> Vec<(HWND, String)> {
        let mut s = Search { pid, found: vec![] };
        unsafe { EnumWindows(Some(each), &mut s as *mut Search as LPARAM) };
        s.found
    }

    #[repr(C)]
    struct PropVariant {
        vt: u16,
        reserved: [u16; 3],
        value: *const u16,
        pad: usize,
    }

    #[repr(C)]
    struct PropertyStoreVtbl {
        query_interface: usize,
        add_ref: usize,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
        get_count: usize,
        get_at: usize,
        get_value: usize,
        set_value: unsafe extern "system" fn(
            *mut c_void,
            *const PROPERTYKEY,
            *const PropVariant,
        ) -> HRESULT,
        commit: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    }

    const IID_IPROPERTYSTORE: GUID = GUID::from_u128(0x886d8eeb_8cf2_4446_8d02_cdba1dbdcf99);
    const PKEY_APP_USER_MODEL: GUID = GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3);

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    /// Edwin's own icons (large, small), from its executable.
    fn icons() -> (HICON, HICON) {
        static ICONS: OnceLock<(usize, usize)> = OnceLock::new();
        let (l, s) = *ICONS.get_or_init(|| {
            let Ok(exe) = std::env::current_exe() else {
                return (0, 0);
            };
            let path = wide(&exe.to_string_lossy());
            let (mut large, mut small): (HICON, HICON) =
                (std::ptr::null_mut(), std::ptr::null_mut());
            unsafe { ExtractIconExW(path.as_ptr(), 0, &mut large, &mut small, 1) };
            (large as usize, small as usize)
        });
        (l as HICON, s as HICON)
    }

    /// Give the window an app identity of Edwin's own, so the taskbar groups
    /// it apart from the user's Edge, under Edwin's name and icon.
    fn brand_window(h: HWND) {
        let exe = std::env::current_exe()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let props = [
            (2, format!("\"{exe}\"")),
            (3, format!("{exe},0")),
            (4, APP_NAME.to_string()),
            (5, APP_ID.to_string()),
        ];
        unsafe {
            CoInitializeEx(std::ptr::null(), COINIT_MULTITHREADED as u32);
            let mut store: *mut c_void = std::ptr::null_mut();
            if SHGetPropertyStoreForWindow(h, &IID_IPROPERTYSTORE, &mut store) >= 0
                && !store.is_null()
            {
                let vtbl = &**(store as *mut *const PropertyStoreVtbl);
                for (pid, value) in &props {
                    let key = PROPERTYKEY {
                        fmtid: PKEY_APP_USER_MODEL,
                        pid: *pid,
                    };
                    let text = wide(value);
                    let var = PropVariant {
                        vt: 31, // VT_LPWSTR
                        reserved: [0; 3],
                        value: text.as_ptr(),
                        pad: 0,
                    };
                    (vtbl.set_value)(store, &key, &var);
                }
                (vtbl.commit)(store);
                (vtbl.release)(store);
            }
            let (large, small) = icons();
            if !large.is_null() {
                SendMessageW(h, WM_SETICON, ICON_BIG as usize, large as isize);
            }
            if !small.is_null() {
                SendMessageW(h, WM_SETICON, ICON_SMALL as usize, small as isize);
            }
        }
    }

    /// Brand the browser's windows not branded yet.
    pub fn brand(pid: u32) {
        static DONE: Mutex<Option<HashSet<usize>>> = Mutex::new(None);
        let current: HashSet<usize> = windows(pid).into_iter().map(|(h, _)| h as usize).collect();
        let mut done = DONE.lock().unwrap_or_else(|e| e.into_inner());
        let done = done.get_or_insert_with(HashSet::new);
        done.retain(|h| current.contains(h));
        for h in current {
            if done.insert(h) {
                brand_window(h as HWND);
            }
        }
    }

    /// Bring the browser's window showing `title` (else any of its windows)
    /// to the foreground.
    pub fn raise(pid: u32, title: &str) {
        let found = windows(pid);
        let h = found
            .iter()
            .find(|(_, t)| !title.is_empty() && t.starts_with(title))
            .or(found.first())
            .map(|(h, _)| *h);
        let Some(h) = h else {
            return;
        };
        unsafe {
            if IsIconic(h) != 0 {
                ShowWindow(h, SW_RESTORE);
            }
            if SetForegroundWindow(h) != 0 && GetForegroundWindow() == h {
                return;
            }
            // Windows lets the process that sent the last input take the
            // foreground: a mouse move by zero counts as input.
            let input = INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 {
                    mi: MOUSEINPUT {
                        dx: 0,
                        dy: 0,
                        mouseData: 0,
                        dwFlags: MOUSEEVENTF_MOVE,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            };
            SendInput(1, &input, std::mem::size_of::<INPUT>() as i32);
            SetForegroundWindow(h);
        }
    }
}

/// Name the profile "Edwin": the browser shows it in window titles and on
/// its profile button.
fn name_profile(profile: &Path) {
    let path = profile.join("Local State");
    let mut state: Value = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| json!({}));
    let Some(root) = state.as_object_mut() else {
        return;
    };
    let entry = root
        .entry("profile")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .map(|p| p.entry("info_cache").or_insert_with(|| json!({})))
        .and_then(Value::as_object_mut)
        .map(|c| c.entry("Default").or_insert_with(|| json!({})))
        .and_then(Value::as_object_mut);
    let Some(entry) = entry else {
        return;
    };
    if entry.get("name").and_then(Value::as_str) == Some("Edwin") {
        return;
    }
    entry.insert("name".into(), json!("Edwin"));
    entry.insert("is_using_default_name".into(), json!(false));
    if let Ok(text) = serde_json::to_string(&state) {
        let _ = std::fs::write(&path, text);
    }
}

fn read_port_file(profile: &Path) -> Option<String> {
    let text = std::fs::read_to_string(profile.join("DevToolsActivePort")).ok()?;
    let mut lines = text.lines();
    let port = lines.next()?.trim().to_string();
    let path = lines.next()?.trim().to_string();
    Some(format!("ws://127.0.0.1:{port}{path}"))
}

struct Tab {
    tab_id: String,
    target_id: String,
    session_id: String,
    world: Option<i64>,
    /// Document (loader) the world was made in.
    loader: String,
    /// The page may have been replaced since: check the world before use.
    recheck: bool,
    /// Isolated worlds created so far; seeds ref numbering so refs from an
    /// earlier page are never reused.
    worlds: u32,
    url: String,
    title: String,
}

pub struct Browser {
    child: Option<Child>,
    cdp: Cdp,
    tabs: Vec<Tab>,
    active: Option<String>,
    /// Tab last brought to the front of its window (input only reaches it).
    front: Option<String>,
    next_tab: u32,
    /// Tab inventory last reported to Claude, to send `browser_state` only on change.
    last_reported: Option<Value>,
    /// Mouse button held down: session, point and button.
    pressed: Option<(String, f64, f64, String)>,
    pub executable: PathBuf,
    #[cfg(windows)]
    pid: Option<u32>,
}

/// What a call would do, for the approval gate and the UI.
#[derive(Debug, Clone, Default)]
pub struct Preview {
    pub consequential: bool,
    /// Presses Enter or Space outside a search field, or drags: read-only
    /// skills refuse it even when it looks harmless.
    pub activates: bool,
    /// Not known to only show things: refused while web changes are off,
    /// where missing a button the risky words do not list would let it through.
    pub acts: bool,
    /// Korean description: "버튼 ‘보내기’ 클릭".
    pub what: String,
    pub url: String,
    pub host: String,
    /// Host a clicked link leads to, when it is a link.
    pub link_host: String,
    /// Off-site link, cross-origin frame or unknown target: a site the user
    /// allowed earlier does not cover it.
    pub always_ask: bool,
    /// Tab the action goes to, and what was described there, to check after
    /// the user took time to approve.
    pub(crate) tab: String,
    pub(crate) target: Option<String>,
}

pub struct Output {
    pub content: Vec<Value>,
    pub is_error: bool,
    /// One-line Korean summary for the job's step list.
    pub summary: String,
}

impl Output {
    fn error(text: impl Into<String>) -> Self {
        let text = text.into();
        Self {
            summary: text.clone(),
            content: vec![json!({"type": "text", "text": text})],
            is_error: true,
        }
    }
}

#[derive(Debug, PartialEq)]
enum Target {
    Coordinate { x: f64, y: f64 },
    Ref { r: String },
}

/// Accepts {"type":"ref","ref":"ref_3"}, {"ref":"ref_3"}, "ref_3",
/// {"type":"coordinate","x":1,"y":2}, {"x":1,"y":2} and [1, 2]: models
/// driving these tools through function calling vary in what they send.
fn parse_target(v: &Value) -> Option<Target> {
    let num = |v: &Value| {
        v.as_f64()
            .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
    };
    match v {
        Value::String(s) if !s.trim().is_empty() => Some(Target::Ref {
            r: s.trim().trim_matches(['[', ']']).to_string(),
        }),
        Value::Array(a) if a.len() == 2 => Some(Target::Coordinate {
            x: num(&a[0])?,
            y: num(&a[1])?,
        }),
        Value::Object(o) => {
            if let Some(r) = o
                .get("ref")
                .and_then(Value::as_str)
                .filter(|r| !r.is_empty())
                && o.get("type").and_then(Value::as_str) != Some("coordinate")
            {
                return Some(Target::Ref {
                    r: r.trim_matches(['[', ']']).to_string(),
                });
            }
            Some(Target::Coordinate {
                x: num(o.get("x")?)?,
                y: num(o.get("y")?)?,
            })
        }
        _ => None,
    }
}

fn stale(r: &str) -> String {
    format!(
        "Error: {r} is stale or not found on the current page. Re-read the page to get fresh references."
    )
}

/// Strip what `browser_state` forbids in titles and URLs.
fn state_text(s: &str) -> String {
    let t: String = s
        .chars()
        .filter(|c| !c.is_control() && *c != '\u{2028}' && *c != '\u{2029}')
        .collect();
    t.chars().take(4000).collect()
}

impl Browser {
    pub async fn launch(executable: &Path, profile: &Path) -> Result<Self> {
        std::fs::create_dir_all(profile).ok();
        // A browser left running on this profile (Edwin restarted): reuse it.
        if let Some(ws) = read_port_file(profile) {
            if let Ok(cdp) = Cdp::connect(&ws).await {
                let mut b = Self::new(None, cdp, executable);
                b.remove_leftover_guides().await;
                return Ok(b);
            }
            let _ = std::fs::remove_file(profile.join("DevToolsActivePort"));
        }
        name_profile(profile);
        let mut cmd = tokio::process::Command::new(executable);
        cmd.arg("--remote-debugging-port=0")
            .arg(format!("--user-data-dir={}", profile.display()))
            .arg("--no-first-run")
            .arg("--no-default-browser-check")
            // Otherwise Edge signs a new profile in to the Windows account and
            // opens a sync tab that Edwin would follow as the active tab.
            .arg("--disable-sync")
            .arg("--disable-features=Translate,msEdgeSidebarV2,CalculateNativeWinOcclusion")
            // Keep painting and handling input while behind other windows.
            .arg("--disable-backgrounding-occluded-windows")
            .arg("--disable-renderer-backgrounding")
            .arg("--disable-background-timer-throttling")
            .arg(format!("--window-size={},{}", WINDOW.0, WINDOW.1))
            .args(proxy_args())
            // No window until a job needs a tab: launching early must not
            // take focus from the launcher.
            .arg("--no-startup-window")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let mut child = cmd
            .spawn()
            .with_context(|| format!("브라우저를 실행할 수 없습니다: {}", executable.display()))?;
        let mut ws = None;
        for _ in 0..150 {
            if let Some(u) = read_port_file(profile) {
                ws = Some(u);
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let cdp = match ws {
            Some(ws) => Cdp::connect(&ws).await,
            None => Err(anyhow!(
                "브라우저가 디버깅 포트를 열지 않았습니다. 같은 프로필의 브라우저 창을 모두 닫고 다시 시도하세요."
            )),
        };
        match cdp {
            Ok(cdp) => Ok(Self::new(Some(child), cdp, executable)),
            Err(e) => {
                let _ = child.start_kill();
                Err(e)
            }
        }
    }

    fn new(child: Option<Child>, cdp: Cdp, executable: &Path) -> Self {
        Self {
            child,
            cdp,
            tabs: vec![],
            active: None,
            front: None,
            next_tab: 1,
            last_reported: None,
            pressed: None,
            executable: executable.to_path_buf(),
            #[cfg(windows)]
            pid: None,
        }
    }

    pub fn is_alive(&mut self) -> bool {
        if self.cdp.is_closed() {
            return false;
        }
        // The process Edwin started has exited.
        !matches!(self.child.as_mut().map(|c| c.try_wait()), Some(Ok(Some(_))))
    }

    /// Forget what Claude was told about tabs: a new conversation starts.
    pub fn reset_reporting(&mut self) {
        self.last_reported = None;
    }

    /// Guide overlays an earlier Edwin left on its pages when it exited
    /// mid-tour: nothing updates them any more.
    async fn remove_leftover_guides(&mut self) {
        if self.sync_tabs().await.is_err() {
            return;
        }
        let ids: Vec<String> = self.tabs.iter().map(|t| t.tab_id.clone()).collect();
        for id in ids {
            let _ = self
                .eval_main(
                    Some(&id),
                    "document.querySelectorAll('edwin-guide').forEach(e => e.remove())",
                    Duration::from_secs(2),
                )
                .await;
        }
    }

    /// Whether the browser still has a page open. Closing its last window
    /// leaves the process running in the background with none.
    pub async fn has_pages(&self) -> bool {
        self.cdp
            .call("Target.getTargets", json!({}), None)
            .await
            .map(|t| {
                t["targetInfos"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|t| t["type"] == "page"))
            })
            .unwrap_or(true)
    }

    /// Bring the browser window forward, e.g. for the user to log in.
    pub async fn bring_to_front(&mut self) -> Result<()> {
        self.sync_tabs().await?;
        let tab = self.tab(None)?;
        let target = tab.target_id.clone();
        if let Ok(w) = self
            .cdp
            .call(
                "Browser.getWindowForTarget",
                json!({"targetId": target}),
                None,
            )
            .await
            && let Some(id) = w.get("windowId")
        {
            let _ = self
                .cdp
                .call(
                    "Browser.setWindowBounds",
                    json!({"windowId": id, "bounds": {"windowState": "normal"}}),
                    None,
                )
                .await;
        }
        self.cdp
            .call("Target.activateTarget", json!({"targetId": target}), None)
            .await?;
        self.front = self.active.clone();
        // activateTarget raises the tab within the browser, but Windows keeps
        // the window behind the app the user is in: raise it from here.
        #[cfg(windows)]
        if let Some(pid) = self.browser_pid().await {
            let title = self.tab(None).map(|t| t.title.clone()).unwrap_or_default();
            foreground::brand(pid);
            foreground::raise(pid, &title);
        }
        Ok(())
    }

    #[cfg(windows)]
    async fn browser_pid(&mut self) -> Option<u32> {
        if self.pid.is_none() {
            self.pid = match self.child.as_ref().and_then(Child::id) {
                Some(id) => Some(id),
                None => {
                    let info = self
                        .cdp
                        .call("SystemInfo.getProcessInfo", json!({}), None)
                        .await
                        .ok()?;
                    info["processInfo"]
                        .as_array()?
                        .iter()
                        .find(|p| p["type"] == "browser")
                        .and_then(|p| p["id"].as_u64())
                        .map(|id| id as u32)
                }
            };
        }
        self.pid
    }

    /// Match our tab list to the browser's pages. Returns tabs that appeared.
    async fn sync_tabs(&mut self) -> Result<Vec<String>> {
        let targets = self.cdp.call("Target.getTargets", json!({}), None).await?;
        let pages: Vec<&Value> = targets["targetInfos"]
            .as_array()
            .map(|a| a.iter().filter(|t| t["type"] == "page").collect())
            .unwrap_or_default();
        let first_sync = self.tabs.is_empty() && self.active.is_none();
        self.tabs
            .retain(|t| pages.iter().any(|p| p["targetId"] == t.target_id.as_str()));
        let mut opened = vec![];
        for p in &pages {
            let target_id = p["targetId"].as_str().unwrap_or_default().to_string();
            let (url, title) = (
                p["url"].as_str().unwrap_or_default(),
                p["title"].as_str().unwrap_or_default(),
            );
            if let Some(t) = self.tabs.iter_mut().find(|t| t.target_id == target_id) {
                t.url = url.into();
                t.title = title.into();
                continue;
            }
            // The page may have closed since getTargets.
            let Ok(attached) = self
                .cdp
                .call(
                    "Target.attachToTarget",
                    json!({"targetId": target_id, "flatten": true}),
                    None,
                )
                .await
            else {
                continue;
            };
            let session_id = attached["sessionId"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            // For Page.javascriptDialogOpening (see Cdp).
            let _ = self
                .cdp
                .call("Page.enable", json!({}), Some(&session_id))
                .await;
            let tab_id = format!("tab-{}", self.next_tab);
            self.next_tab += 1;
            if !first_sync {
                opened.push(tab_id.clone());
            }
            self.tabs.push(Tab {
                tab_id,
                target_id,
                session_id,
                world: None,
                loader: String::new(),
                recheck: false,
                worlds: 0,
                url: url.into(),
                title: title.into(),
            });
        }
        if self.tabs.is_empty() {
            self.cdp
                .call("Target.createTarget", json!({"url": "about:blank"}), None)
                .await?;
            return Box::pin(self.sync_tabs()).await;
        }
        if self
            .active
            .as_ref()
            .is_none_or(|a| !self.tabs.iter().any(|t| &t.tab_id == a))
        {
            self.active = self.tabs.last().map(|t| t.tab_id.clone());
        }
        #[cfg(windows)]
        if let Some(pid) = self.browser_pid().await {
            foreground::brand(pid);
        }
        Ok(opened)
    }

    fn tab(&self, tab_id: Option<&str>) -> Result<&Tab> {
        let id = tab_id
            .map(str::to_string)
            .or_else(|| self.active.clone())
            .ok_or_else(|| anyhow!("No tabs are open."))?;
        self.tabs
            .iter()
            .find(|t| t.tab_id == id)
            .ok_or_else(|| anyhow!("Error: No tab with tab_id {id}. Use list_tabs."))
    }

    fn tab_index(&self, tab_id: Option<&str>) -> Result<usize> {
        let id = self.tab(tab_id)?.tab_id.clone();
        Ok(self.tabs.iter().position(|t| t.tab_id == id).unwrap())
    }

    /// Show the tab in its window: background tabs neither paint nor take input.
    async fn bring(&mut self, tab_id: Option<&str>) -> Result<()> {
        let tab = self.tab(tab_id)?;
        let (id, target) = (tab.tab_id.clone(), tab.target_id.clone());
        // The user may have switched tabs since, or the tab opened in the background.
        if self.front.as_deref() == Some(id.as_str())
            && self
                .doc_state(Some(&id), "visibilityState", Duration::from_secs(1))
                .await
                .is_some_and(|v| v == "visible")
        {
            return Ok(());
        }
        // A minimized window is hidden: input and screenshots would not work.
        if let Ok(w) = self
            .cdp
            .call(
                "Browser.getWindowForTarget",
                json!({"targetId": target}),
                None,
            )
            .await
            && w["bounds"]["windowState"] == "minimized"
        {
            let _ = self
                .cdp
                .call(
                    "Browser.setWindowBounds",
                    json!({"windowId": w["windowId"], "bounds": {"windowState": "normal"}}),
                    None,
                )
                .await;
        }
        self.cdp
            .call("Target.activateTarget", json!({"targetId": target}), None)
            .await?;
        self.front = Some(id);
        tokio::time::sleep(Duration::from_millis(150)).await;
        Ok(())
    }

    async fn session(&self, tab_id: Option<&str>) -> Result<String> {
        Ok(self.tab(tab_id)?.session_id.clone())
    }

    /// `document.<prop>` read in Edwin's isolated world, where the page
    /// cannot redefine it.
    async fn doc_state(
        &mut self,
        tab_id: Option<&str>,
        prop: &str,
        wait: Duration,
    ) -> Option<String> {
        let v = tokio::time::timeout(wait, self.js(tab_id, &format!("document.{prop}")))
            .await
            .ok()?
            .ok()?;
        v.as_str().map(str::to_string)
    }

    /// Evaluate in the page's main world (only for location and leftover guides).
    async fn eval_main(
        &self,
        tab_id: Option<&str>,
        expr: &str,
        timeout: Duration,
    ) -> Result<Value> {
        let s = self.session(tab_id).await?;
        let r = self
            .cdp
            .call_timeout(
                "Runtime.evaluate",
                json!({"expression": expr, "returnByValue": true}),
                Some(&s),
                timeout,
            )
            .await?;
        Ok(r["result"]["value"].clone())
    }

    /// Evaluate in Edwin's isolated world, creating it (and loading the
    /// helpers) when the page has been replaced.
    async fn js(&mut self, tab_id: Option<&str>, expr: &str) -> Result<Value> {
        let idx = self.tab_index(tab_id)?;
        let session = self.tabs[idx].session_id.clone();
        for attempt in 0..2 {
            let ctx = match self.tabs[idx].world {
                Some(c) if attempt == 0 && !self.tabs[idx].recheck => c,
                _ => self.world(idx, &session).await?,
            };
            let r = self
                .cdp
                .call(
                    "Runtime.evaluate",
                    json!({"expression": expr, "contextId": ctx, "returnByValue": true, "awaitPromise": true}),
                    Some(&session),
                )
                .await;
            match r {
                Ok(v) if v.get("exceptionDetails").is_none() => {
                    return Ok(v["result"]["value"].clone());
                }
                Ok(v) => {
                    let msg = v["exceptionDetails"]["exception"]["description"]
                        .as_str()
                        .or(v["exceptionDetails"]["text"].as_str())
                        .unwrap_or("script error")
                        .to_string();
                    // Helpers missing: the document changed under the old world.
                    if attempt == 0 && msg.contains("__edwin") {
                        continue;
                    }
                    bail!("{msg}");
                }
                Err(_) if attempt == 0 => {}
                Err(e) => return Err(e),
            }
        }
        bail!("page script failed")
    }

    /// The tab's isolated world, made anew (with the helpers loaded) unless
    /// the document is the one the current world was made in and that world
    /// still answers: it remembers fields that were password fields.
    async fn world(&mut self, idx: usize, session: &str) -> Result<i64> {
        self.tabs[idx].recheck = false;
        let tree = self
            .cdp
            .call("Page.getFrameTree", json!({}), Some(session))
            .await?;
        let frame = &tree["frameTree"]["frame"];
        let loader = frame["loaderId"].as_str().unwrap_or_default().to_string();
        if let Some(c) = self.tabs[idx].world
            && !loader.is_empty()
            && loader == self.tabs[idx].loader
        {
            let probe =
                json!({"expression": "typeof __edwin", "contextId": c, "returnByValue": true});
            let alive = self
                .cdp
                .call_timeout(
                    "Runtime.evaluate",
                    probe,
                    Some(session),
                    Duration::from_secs(2),
                )
                .await
                .is_ok_and(|v| v["result"]["value"] == "object");
            if alive {
                return Ok(c);
            }
        }
        let w = self
            .cdp
            .call(
                "Page.createIsolatedWorld",
                json!({"frameId": frame["id"], "worldName": "edwin"}),
                Some(session),
            )
            .await?;
        let c = w["executionContextId"]
            .as_i64()
            .ok_or_else(|| anyhow!("isolated world"))?;
        let seed = self.tabs[idx].worlds * 10_000;
        self.tabs[idx].worlds += 1;
        let load = json!({"expression": format!("globalThis.__edwinSeed={seed};{PAGE_JS}"), "contextId": c});
        self.cdp
            .call("Runtime.evaluate", load, Some(session))
            .await?;
        self.tabs[idx].world = Some(c);
        self.tabs[idx].loader = loader;
        Ok(c)
    }

    /// CSS-pixel viewport and the factor from CSS pixels to image pixels.
    async fn metrics(&mut self, tab_id: Option<&str>) -> Result<(f64, f64, f64, f64)> {
        let v = self.js(tab_id, "__edwin.viewport()").await?;
        let (w, h, dpr) = (
            v["w"].as_f64().unwrap_or(1280.0),
            v["h"].as_f64().unwrap_or(800.0),
            v["dpr"].as_f64().unwrap_or(1.0),
        );
        let scale = (MAX_IMAGE / w.max(h)).min(1.0);
        Ok((w, h, dpr, scale))
    }

    /// Scroll position of the viewport in the document, in CSS pixels.
    async fn scroll_offset(&mut self, tab_id: Option<&str>) -> Result<(f64, f64)> {
        let v = self
            .js(tab_id, "[visualViewport.pageLeft, visualViewport.pageTop]")
            .await?;
        Ok((v[0].as_f64().unwrap_or(0.0), v[1].as_f64().unwrap_or(0.0)))
    }

    /// `__edwin.<f>(x, y, node)` with the node the browser hit-tests at the
    /// viewport point: unlike elementFromPoint, it sees into closed shadow
    /// roots. Falls back to `__edwin.<f>(x, y)`.
    async fn at_point(&mut self, tab_id: Option<&str>, x: f64, y: f64, f: &str) -> Result<Value> {
        match self.hit_node(tab_id, x, y, f).await {
            Ok(v) => Ok(v),
            Err(_) => self.js(tab_id, &format!("__edwin.{f}({x}, {y})")).await,
        }
    }

    async fn hit_node(&mut self, tab_id: Option<&str>, x: f64, y: f64, f: &str) -> Result<Value> {
        let (sx, sy) = self.scroll_offset(tab_id).await?;
        let idx = self.tab_index(tab_id)?;
        let session = self.tabs[idx].session_id.clone();
        let ctx = self.tabs[idx]
            .world
            .ok_or_else(|| anyhow!("isolated world"))?;
        let n = self
            .cdp
            .call(
                "DOM.getNodeForLocation",
                json!({"x": (x + sx).round() as i64, "y": (y + sy).round() as i64, "includeUserAgentShadowDOM": false}),
                Some(&session),
            )
            .await?;
        let o = self
            .cdp
            .call(
                "DOM.resolveNode",
                json!({"backendNodeId": n["backendNodeId"], "executionContextId": ctx}),
                Some(&session),
            )
            .await?;
        let id = o["object"]["objectId"]
            .as_str()
            .ok_or_else(|| anyhow!("node"))?
            .to_string();
        let r = self
            .cdp
            .call(
                "Runtime.callFunctionOn",
                json!({
                    "objectId": id,
                    "functionDeclaration": format!("function(x, y) {{ return __edwin.{f}(x, y, this); }}"),
                    "arguments": [{"value": x}, {"value": y}],
                    "returnByValue": true,
                }),
                Some(&session),
            )
            .await;
        let _ = self
            .cdp
            .call(
                "Runtime.releaseObject",
                json!({"objectId": id}),
                Some(&session),
            )
            .await;
        let r = r?;
        if r.get("exceptionDetails").is_some() {
            bail!("page script failed");
        }
        Ok(r["result"]["value"].clone())
    }

    /// Wait for a navigation the last action may have started.
    async fn settle(&mut self, tab_id: Option<&str>, max: Duration) {
        tokio::time::sleep(Duration::from_millis(250)).await;
        let deadline = tokio::time::Instant::now() + max;
        while tokio::time::Instant::now() < deadline {
            if self
                .doc_state(tab_id, "readyState", Duration::from_secs(2))
                .await
                .is_some_and(|v| v == "complete")
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    async fn mouse(
        &mut self,
        tab_id: Option<&str>,
        kind: &str,
        (x, y): (f64, f64),
        button: &str,
        clicks: i64,
        modifiers: i64,
    ) -> Result<()> {
        let s = self.session(tab_id).await?;
        let buttons = match (kind, button) {
            ("mousePressed", "left") => 1,
            ("mousePressed", "right") => 2,
            ("mousePressed", "middle") => 4,
            _ => 0,
        };
        match kind {
            "mousePressed" => self.pressed = Some((s.clone(), x, y, button.to_string())),
            "mouseReleased" => self.pressed = None,
            _ => {}
        }
        self.cdp
            .call(
                "Input.dispatchMouseEvent",
                json!({"type": kind, "x": x, "y": y, "button": button, "buttons": buttons, "clickCount": clicks, "modifiers": modifiers}),
                Some(&s),
            )
            .await?;
        Ok(())
    }

    /// Resolve a target to CSS-pixel coordinates (scrolling a ref into view).
    /// `exact`: fail when something else (an overlay) covers the ref there.
    async fn point(
        &mut self,
        tab_id: Option<&str>,
        target: &Target,
        exact: bool,
    ) -> Result<(f64, f64), String> {
        match target {
            Target::Coordinate { x, y } => {
                let (_, _, _, scale) = self
                    .metrics(tab_id)
                    .await
                    .map_err(|e| format!("Error: {e}"))?;
                Ok((x / scale, y / scale))
            }
            Target::Ref { r } => {
                let v = self
                    .js(tab_id, &format!("__edwin.point({})", json!(r)))
                    .await
                    .map_err(|e| format!("Error: {e}"))?;
                if v.get("error").is_some() {
                    return Err(stale(r));
                }
                if exact && v["hit"] != json!(true) {
                    return Err(format!(
                        "Error: {r} was not clicked: {}. Re-read the page or take a screenshot.",
                        v["why"]
                            .as_str()
                            .unwrap_or("it cannot be hit at its position")
                    ));
                }
                Ok((
                    v["x"].as_f64().unwrap_or(0.0),
                    v["y"].as_f64().unwrap_or(0.0),
                ))
            }
        }
    }

    async fn capture(&mut self, tab_id: Option<&str>, region: Option<[f64; 4]>) -> Result<String> {
        self.bring(tab_id).await?;
        let session = self.session(tab_id).await?;
        let (w, h, _dpr, scale) = self.metrics(tab_id).await?;
        let mut params = json!({"format": "png", "captureBeyondViewport": false});
        let (out_w, out_h) = match region {
            None => ((w * scale).round(), (h * scale).round()),
            Some([x0, y0, x1, y1]) => {
                // The clip is in document coordinates.
                let (sx, sy) = self.scroll_offset(tab_id).await?;
                let (cx0, cy0) = (x0.min(x1) / scale + sx, y0.min(y1) / scale + sy);
                let (cw, ch) = (
                    ((x1 - x0).abs() / scale).max(1.0),
                    ((y1 - y0).abs() / scale).max(1.0),
                );
                params["clip"] = json!({"x": cx0, "y": cy0, "width": cw, "height": ch, "scale": 1});
                // Upscale the crop to fill the image budget, at most 4x.
                let f = (MAX_IMAGE / cw.max(ch)).min(4.0);
                ((cw * f).round(), (ch * f).round())
            }
        };
        let shot = self
            .cdp
            .call("Page.captureScreenshot", params, Some(&session))
            .await?;
        let data = base64::engine::general_purpose::STANDARD
            .decode(shot["data"].as_str().unwrap_or_default())?;
        let img = image::load_from_memory(&data)?;
        let (tw, th) = (out_w.max(1.0) as u32, out_h.max(1.0) as u32);
        let img = if img.width() != tw || img.height() != th {
            img.resize_exact(tw, th, image::imageops::FilterType::Triangle)
        } else {
            img
        };
        let mut png = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)?;
        Ok(base64::engine::general_purpose::STANDARD.encode(png))
    }

    /// The full tab inventory as a `browser_state` block.
    fn state_block(&self, changes: Vec<Value>) -> Value {
        let tabs: Vec<Value> = self
            .tabs
            .iter()
            .map(|t| {
                let mut v = json!({"tab_id": t.tab_id, "title": state_text(&t.title), "url": state_text(&t.url)});
                if self.active.as_deref() == Some(t.tab_id.as_str()) {
                    v["active"] = json!(true);
                }
                v
            })
            .collect();
        let mut b = json!({"type": "browser_state", "tabs": tabs});
        if !changes.is_empty() {
            b["state_changes"] = json!(changes);
        }
        b
    }

    /// Evaluate in Edwin's isolated world of the active tab (guided tours,
    /// browser_probe).
    pub async fn eval_isolated(&mut self, expr: &str) -> Result<Value> {
        self.js(None, expr).await
    }

    pub async fn eval_isolated_in(&mut self, tab_id: &str, expr: &str) -> Result<Value> {
        self.js(Some(tab_id), expr).await
    }

    /// Make the tab the user is looking at the active one (they opened or
    /// switched tabs themselves). Returns the tab that was active before.
    pub async fn follow_visible_tab(&mut self) -> Result<Option<String>> {
        self.sync_tabs().await?;
        if self.tabs.len() < 2 {
            return Ok(None);
        }
        let visible = |v: Option<String>| v.is_some_and(|v| v == "visible");
        let wait = Duration::from_secs(1);
        if let Some(cur) = self.active.clone()
            && visible(self.doc_state(Some(&cur), "visibilityState", wait).await)
        {
            return Ok(None);
        }
        let ids: Vec<String> = self.tabs.iter().map(|t| t.tab_id.clone()).collect();
        for id in ids {
            if visible(self.doc_state(Some(&id), "visibilityState", wait).await) {
                let previous = self.active.replace(id.clone());
                self.front = Some(id);
                return Ok(previous);
            }
        }
        Ok(None)
    }

    pub fn current_url(&self) -> String {
        self.tab(None).map(|t| t.url.clone()).unwrap_or_default()
    }

    // -----------------------------------------------------------------------
    // Approval

    pub async fn preview(&mut self, name: &str, input: &Value) -> Preview {
        let tab_id = input.get("tab_id").and_then(Value::as_str);
        let _ = self.sync_tabs().await;
        let (tab, url) = self
            .tab(tab_id)
            .map(|t| (t.tab_id.clone(), t.url.clone()))
            .unwrap_or_default();
        let host = reqwest::Url::parse(&url)
            .ok()
            .filter(|u| matches!(u.scheme(), "http" | "https"))
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_default();
        let mut p = Preview {
            what: describe_call(name, input),
            url,
            host,
            tab,
            ..Default::default()
        };
        match name {
            "left_click" | "double_click" | "triple_click" | "middle_click" => {
                match self.describe_target(tab_id, &input["target"]).await {
                    Some(d) => {
                        p.what = format!(
                            "{} ‘{}’ 클릭",
                            role_ko(d["role"].as_str().unwrap_or("")),
                            d["name"].as_str().unwrap_or("")
                        );
                        let hit = self.hit_target(tab_id, &input["target"]).await;
                        p.consequential = click_is_consequential(&d)
                            || hit.as_ref().is_some_and(click_is_consequential);
                        p.acts = !click_only_views(&d)
                            || hit.as_ref().is_some_and(|h| !click_only_views(h));
                        p.link_host = [Some(&d), hit.as_ref()]
                            .into_iter()
                            .flatten()
                            .map(|d| link_host(&p.url, d, false))
                            .find(|h| !h.is_empty())
                            .unwrap_or_default();
                        p.always_ask = d["opaque"] == json!(true)
                            || hit.as_ref().is_some_and(|h| h["opaque"] == json!(true))
                            || (!p.link_host.is_empty() && p.link_host != p.host);
                        p.target = Some(fingerprint(&d));
                    }
                    // The page did not say what is there: ask.
                    None => (p.consequential, p.always_ask) = (true, true),
                }
            }
            "form_input" => {
                let d = self.describe_target(tab_id, &input["target"]).await;
                (p.consequential, p.activates) = form_input_risk(d.as_ref());
                p.acts = !d.as_ref().is_some_and(plain_field);
                p.always_ask = d.as_ref().is_none_or(|d| d["opaque"] == json!(true));
                if let Some(d) = d {
                    p.what = format!(
                        "{} ‘{}’ 입력",
                        role_ko(d["role"].as_str().unwrap_or("")),
                        d["name"].as_str().unwrap_or("")
                    );
                    p.target = Some(fingerprint(&d));
                }
            }
            // Documents and message boxes save what is typed as it is typed.
            "type" => {
                let d = self.js(tab_id, "__edwin.describeFocused()").await;
                p.acts = !d.is_ok_and(|d| plain_field(&d));
            }
            "left_click_drag" => {
                let from = self.describe_target(tab_id, &input["from"]).await;
                let to = self.describe_target(tab_id, &input["target"]).await;
                let hits = [
                    self.hit_target(tab_id, &input["from"]).await,
                    self.hit_target(tab_id, &input["target"]).await,
                ];
                p.activates = true;
                p.consequential = match (from, to) {
                    (Some(a), Some(b)) => {
                        click_is_consequential(&a)
                            || click_is_consequential(&b)
                            || hits.iter().flatten().any(click_is_consequential)
                            || drag_is_click(&input["from"], &input["target"])
                    }
                    _ => {
                        p.always_ask = true;
                        true
                    }
                };
            }
            "key" => {
                if let Ok(seq) = keys::parse_sequence(input["text"].as_str().unwrap_or_default())
                    && seq
                        .iter()
                        .any(|c| !keys::navigation(c) || keys::changes_value(c))
                {
                    let Ok(d) = self.js(tab_id, "__edwin.describeFocused()").await else {
                        (p.consequential, p.activates, p.always_ask) = (true, true, true);
                        return p;
                    };
                    let repeat = input.get("repeat").and_then(Value::as_u64).unwrap_or(1);
                    (p.consequential, p.activates) = key_risk(&seq, repeat, &d);
                    p.acts = !d.is_null() && d["editable"] == json!(true) && !plain_field(&d);
                    if seq.iter().any(keys::activates) {
                        p.link_host = link_host(&p.url, &d, keys::presses_enter(&seq));
                    }
                    p.always_ask = d["opaque"] == json!(true)
                        || (!p.link_host.is_empty() && p.link_host != p.host);
                    if !d.is_null() {
                        p.what = format!(
                            "‘{}’에서 {} 키",
                            d["name"].as_str().unwrap_or("입력란"),
                            input["text"].as_str().unwrap_or("Enter")
                        );
                    }
                    p.target = Some(fingerprint(&d));
                }
            }
            _ => {}
        }
        p
    }

    /// Err when the tab, page or target `p` described changed while the user
    /// was deciding: the approval was for what they saw.
    pub async fn still_as_previewed(
        &mut self,
        p: &Preview,
        name: &str,
        input: &Value,
    ) -> Result<(), String> {
        let tab_id = input.get("tab_id").and_then(Value::as_str);
        let _ = self.sync_tabs().await;
        let (tab, url) = self
            .tab(tab_id)
            .map(|t| (t.tab_id.clone(), t.url.clone()))
            .unwrap_or_default();
        if tab != p.tab {
            return Err("the active tab changed".into());
        }
        if without_fragment(&url) != without_fragment(&p.url) {
            return Err(format!("the page moved to {url}"));
        }
        let Some(before) = &p.target else {
            return Ok(());
        };
        let now = match name {
            "key" => self.js(tab_id, "__edwin.describeFocused()").await.ok(),
            _ => self.describe_target(tab_id, &input["target"]).await,
        };
        match now {
            Some(d) if fingerprint(&d) == *before => Ok(()),
            _ => Err("the element it was aimed at changed".into()),
        }
    }

    async fn describe_target(&mut self, tab_id: Option<&str>, target: &Value) -> Option<Value> {
        let d = match parse_target(target)? {
            Target::Ref { r } => self
                .js(tab_id, &format!("__edwin.describeRef({})", json!(r)))
                .await
                .ok(),
            Target::Coordinate { x, y } => {
                let (.., s) = self.metrics(tab_id).await.ok()?;
                self.at_point(tab_id, x / s, y / s, "describeAt").await.ok()
            }
        };
        d.filter(|d| !d.is_null())
    }

    /// For a ref: the element a click at its point would land on, which may
    /// be a control nested inside it (an icon button in a card).
    async fn hit_target(&mut self, tab_id: Option<&str>, target: &Value) -> Option<Value> {
        let Target::Ref { r } = parse_target(target)? else {
            return None;
        };
        let v = self
            .js(tab_id, &format!("__edwin.point({})", json!(r)))
            .await
            .ok()?;
        if v["hit"] != json!(true) {
            return None;
        }
        let (x, y) = (v["x"].as_f64()?, v["y"].as_f64()?);
        self.at_point(tab_id, x, y, "describeAt")
            .await
            .ok()
            .filter(|d| !d.is_null())
    }

    // -----------------------------------------------------------------------
    // Execution

    pub async fn execute(&mut self, name: &str, input: &Value) -> Output {
        if DISABLED_MEMBERS.contains(&name) {
            return Output::error(format!("Error: {name} is not enabled in this environment."));
        }
        if let Err(e) = self.sync_tabs().await {
            return Output::error(format!("Error: {e}"));
        }
        let tab_id = input
            .get("tab_id")
            .and_then(Value::as_str)
            .map(str::to_string);
        if let Some(t) = &tab_id
            && !self.tabs.iter().any(|x| &x.tab_id == t)
        {
            return Output::error(format!("Error: No tab with tab_id {t}. Use list_tabs."));
        }
        let acted = self
            .tab(tab_id.as_deref())
            .ok()
            .map(|t| t.session_id.clone());
        let result = self.run(name, input, tab_id.as_deref()).await;
        // A drag that failed halfway leaves the button down.
        self.release_mouse().await;
        let (dialogs, dropped) = self.cdp.take_dialogs();
        let mut out = match result {
            Err(e) => {
                let _ = self.sync_tabs().await;
                let msg = e.to_string();
                Output::error(if msg.starts_with("Error:") {
                    msg
                } else {
                    format!("Error: {msg}")
                })
            }
            Ok(Step::Tabs(changes)) => {
                let _ = self.sync_tabs().await;
                let block = self.state_block(changes);
                self.last_reported = Some(block["tabs"].clone());
                Output {
                    summary: describe_call(name, input),
                    content: vec![block],
                    is_error: false,
                }
            }
            Ok(Step::Done { text, image }) => {
                let opened = self.sync_tabs().await.unwrap_or_default();
                // The browser shows a tab the page opened: follow it.
                if let Some(last) = opened.last() {
                    self.active = Some(last.clone());
                }
                let mut content = vec![];
                if let Some(t) = &text {
                    content.push(json!({"type": "text", "text": t}));
                }
                if let Some(img) = image {
                    content.push(json!({"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": img}}));
                }
                let changes: Vec<Value> = opened
                    .iter()
                    .map(|t| json!({"type": "tab_opened", "tab_id": t}))
                    .collect();
                let block = self.state_block(changes.clone());
                if !changes.is_empty() || self.last_reported.as_ref() != Some(&block["tabs"]) {
                    self.last_reported = Some(block["tabs"].clone());
                    content.push(block);
                }
                let summary: String = text
                    .as_deref()
                    .map(|t| t.lines().next().unwrap_or("").chars().take(120).collect())
                    .unwrap_or_default();
                Output {
                    summary: format!("{} — {summary}", describe_call(name, input)),
                    content,
                    is_error: false,
                }
            }
        };
        for d in dialogs {
            let how = if d.accepted {
                "accepted"
            } else {
                "dismissed (cancel)"
            };
            // Text from other tabs stays out: they may be on sites the
            // task may not read.
            let text = if d.session_id.is_some() && d.session_id == acted {
                format!(
                    "The page opened a JavaScript {} dialog, which was {how}: {:?}",
                    d.kind, d.text
                )
            } else {
                let page = self
                    .tabs
                    .iter()
                    .find(|t| Some(&t.session_id) == d.session_id.as_ref())
                    .map_or("Another page".to_string(), |t| {
                        format!("The page in {}", t.tab_id)
                    });
                format!(
                    "{page} opened a JavaScript {} dialog, which was {how}.",
                    d.kind
                )
            };
            out.content.push(json!({"type": "text", "text": text}));
        }
        if dropped > 0 {
            out.content.push(json!({"type": "text", "text": format!("{dropped} more JavaScript dialogs were closed.")}));
        }
        out
    }

    /// Close the pages' dialogs while a web task runs; otherwise the user
    /// answers them.
    pub fn handle_dialogs(&self, on: bool) {
        self.cdp.set_handling(on);
    }

    /// Release a mouse button an interrupted click or drag left held down.
    pub async fn release_mouse(&mut self) {
        if let Some((s, x, y, button)) = self.pressed.take() {
            let _ = self
                .cdp
                .call_timeout(
                    "Input.dispatchMouseEvent",
                    json!({"type": "mouseReleased", "x": x, "y": y, "button": button, "buttons": 0, "clickCount": 1}),
                    Some(&s),
                    Duration::from_secs(2),
                )
                .await;
        }
    }

    /// Accept confirm dialogs while an action the user approved runs.
    pub fn set_approved(&self, on: bool) {
        self.cdp.set_approved(on);
    }

    /// URL of a tab (None: the active one).
    pub fn tab_url(&self, tab_id: Option<&str>) -> String {
        self.tab(tab_id).map(|t| t.url.clone()).unwrap_or_default()
    }

    pub fn active_tab(&self) -> Option<String> {
        self.active.clone()
    }

    async fn run(&mut self, name: &str, input: &Value, tab_id: Option<&str>) -> Result<Step> {
        let s = |k: &str| {
            input
                .get(k)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let target = || {
            parse_target(&input["target"]).ok_or_else(|| {
                anyhow!("Error: target must be a ref ({{\"type\": \"ref\", \"ref\": \"ref_3\"}}) or a coordinate ({{\"type\": \"coordinate\", \"x\": 100, \"y\": 200}}).")
            })
        };
        let done = |t: String| {
            Ok(Step::Done {
                text: Some(t),
                image: None,
            })
        };
        if !is_tab_management(name) && name != "wait" {
            self.bring(tab_id).await?;
        }
        match name {
            "navigate" => self.navigate(tab_id, &s("url")).await,
            "screenshot" => {
                let img = self.capture(tab_id, None).await?;
                Ok(Step::Done {
                    text: None,
                    image: Some(img),
                })
            }
            "zoom" => {
                let r: Vec<f64> = serde_json::from_value(input["region"].clone())
                    .map_err(|_| anyhow!("Error: region must be [x0, y0, x1, y1]."))?;
                let region: [f64; 4] = r
                    .try_into()
                    .map_err(|_| anyhow!("Error: region must be [x0, y0, x1, y1]."))?;
                let img = self.capture(tab_id, Some(region)).await?;
                Ok(Step::Done {
                    text: None,
                    image: Some(img),
                })
            }
            "left_click" | "right_click" | "middle_click" | "double_click" | "triple_click" => {
                let t = target()?;
                let (x, y) = self.point(tab_id, &t, true).await.map_err(|e| anyhow!(e))?;
                let mods = match input.get("modifiers").and_then(Value::as_str) {
                    Some(m) => keys::parse_modifiers(m).map_err(|e| anyhow!("Error: {e}"))?,
                    None => 0,
                };
                let (button, clicks) = match name {
                    "right_click" => ("right", 1),
                    "middle_click" => ("middle", 1),
                    "double_click" => ("left", 2),
                    "triple_click" => ("left", 3),
                    _ => ("left", 1),
                };
                self.mouse(tab_id, "mouseMoved", (x, y), "none", 0, mods)
                    .await?;
                // Later clicks of a double or triple click must land on what
                // the first did: a click may render a "pay" button in place.
                let under = async |b: &mut Self| {
                    b.at_point(tab_id, x, y, "describeAt")
                        .await
                        .ok()
                        .map(|d| fingerprint(&d))
                };
                let first = if clicks > 1 { under(self).await } else { None };
                for n in 1..=clicks {
                    if n > 1 && (first.is_none() || under(self).await != first) {
                        self.settle(tab_id, Duration::from_secs(10)).await;
                        bail!(
                            "Error: The page changed under the pointer after click {} of {clicks}, so Edwin did not click again. Take a screenshot and decide again.",
                            n - 1
                        );
                    }
                    self.mouse(tab_id, "mousePressed", (x, y), button, n, mods)
                        .await?;
                    self.mouse(tab_id, "mouseReleased", (x, y), button, n, mods)
                        .await?;
                }
                self.settle(tab_id, Duration::from_secs(10)).await;
                done(match &t {
                    Target::Ref { r } => format!("Clicked element {r}."),
                    Target::Coordinate { .. } => format!(
                        "Clicked at ({}, {}).",
                        input["target"]["x"], input["target"]["y"]
                    ),
                })
            }
            "hover" | "mouse_move" => {
                let t = target()?;
                let (x, y) = self
                    .point(tab_id, &t, false)
                    .await
                    .map_err(|e| anyhow!(e))?;
                self.mouse(tab_id, "mouseMoved", (x, y), "none", 0, 0)
                    .await?;
                done(format!("{} done.", name))
            }
            "left_click_drag" => {
                let from = parse_target(&input["from"])
                    .ok_or_else(|| anyhow!("Error: from must be a coordinate target."))?;
                let to = target()?;
                let (x0, y0) = self
                    .point(tab_id, &from, true)
                    .await
                    .map_err(|e| anyhow!(e))?;
                let (x1, y1) = self
                    .point(tab_id, &to, true)
                    .await
                    .map_err(|e| anyhow!(e))?;
                if self.at_point(tab_id, x1, y1, "secretAt").await? == json!(true) {
                    bail!(
                        "Error: Dropping onto a password, code or card field, or into a frame Edwin cannot inspect, is not allowed. Ask the user with ask_user."
                    );
                }
                self.mouse(tab_id, "mouseMoved", (x0, y0), "none", 0, 0)
                    .await?;
                self.mouse(tab_id, "mousePressed", (x0, y0), "left", 1, 0)
                    .await?;
                for i in 1..=8 {
                    let f = i as f64 / 8.0;
                    let s = self.session(tab_id).await?;
                    self.cdp
                        .call("Input.dispatchMouseEvent", json!({"type": "mouseMoved", "x": x0 + (x1 - x0) * f, "y": y0 + (y1 - y0) * f, "button": "left", "buttons": 1}), Some(&s))
                        .await?;
                }
                self.mouse(tab_id, "mouseReleased", (x1, y1), "left", 1, 0)
                    .await?;
                done("Dragged.".into())
            }
            "scroll" => {
                // Without a target, scroll the middle of the viewport.
                let (x, y) = match parse_target(&input["target"]) {
                    Some(t) => self
                        .point(tab_id, &t, false)
                        .await
                        .map_err(|e| anyhow!(e))?,
                    None => {
                        let (w, h, ..) = self.metrics(tab_id).await?;
                        (w / 2.0, h / 2.0)
                    }
                };
                let amount = input
                    .get("scroll_amount")
                    .and_then(Value::as_f64)
                    .unwrap_or(3.0)
                    .clamp(1.0, 10.0);
                let dir = if input.get("scroll_direction").is_some() {
                    s("scroll_direction")
                } else {
                    s("direction")
                };
                let (dx, dy) = match dir.as_str() {
                    "up" => (0.0, -amount * 100.0),
                    "down" => (0.0, amount * 100.0),
                    "left" => (-amount * 100.0, 0.0),
                    "right" => (amount * 100.0, 0.0),
                    _ => bail!("Error: scroll_direction must be up, down, left or right."),
                };
                let sess = self.session(tab_id).await?;
                let wheel = self
                    .cdp
                    .call_timeout(
                        "Input.dispatchMouseEvent",
                        json!({"type": "mouseWheel", "x": x, "y": y, "deltaX": dx, "deltaY": dy}),
                        Some(&sess),
                        Duration::from_secs(4),
                    )
                    .await;
                // The renderer may not ack wheel events (window hidden): scroll from script.
                if wheel.is_err() {
                    self.js(tab_id, &format!("__edwin.scrollAt({x}, {y}, {dx}, {dy})"))
                        .await?;
                }
                tokio::time::sleep(Duration::from_millis(300)).await;
                done(format!("Scrolled {dir} by {amount}."))
            }
            "scroll_to" => {
                let Target::Ref { r } = target()? else {
                    bail!("Error: scroll_to needs a ref target.")
                };
                let v = self
                    .js(tab_id, &format!("__edwin.scrollTo({})", json!(r)))
                    .await?;
                if v.get("error").is_some() {
                    bail!(stale(&r));
                }
                done(format!("Scrolled {r} into view."))
            }
            "type" => {
                self.refuse_secret_focus(tab_id).await?;
                let text = s("text");
                let sess = self.session(tab_id).await?;
                self.cdp
                    .call("Input.insertText", json!({"text": text}), Some(&sess))
                    .await?;
                done(format!("Typed {} characters.", text.chars().count()))
            }
            "key" => {
                let text = s("text");
                let seq = keys::parse_sequence(&text).map_err(|e| anyhow!("Error: {e}"))?;
                let repeat = input
                    .get("repeat")
                    .and_then(Value::as_u64)
                    .unwrap_or(1)
                    .clamp(1, 100);
                let sess = self.session(tab_id).await?;
                for _ in 0..repeat {
                    for c in &seq {
                        // Focus may have moved (Tab, an auto-advancing code field).
                        if keys::chord_enters_text(c) {
                            self.refuse_secret_focus(tab_id).await?;
                        }
                        let (down, up) = keys::events(c);
                        self.cdp
                            .call("Input.dispatchKeyEvent", down, Some(&sess))
                            .await?;
                        self.cdp
                            .call("Input.dispatchKeyEvent", up, Some(&sess))
                            .await?;
                    }
                }
                if keys::presses_enter(&seq) {
                    self.settle(tab_id, Duration::from_secs(10)).await;
                }
                done(format!(
                    "Pressed {text}{}.",
                    if repeat > 1 {
                        format!(" {repeat} times")
                    } else {
                        String::new()
                    }
                ))
            }
            "wait" => {
                let secs = input
                    .get("duration")
                    .and_then(Value::as_f64)
                    .unwrap_or(1.0)
                    .clamp(0.0, 30.0);
                tokio::time::sleep(Duration::from_secs_f64(secs)).await;
                done(format!("Waited {secs} seconds."))
            }
            "read_page" => {
                let filter = input.get("filter").cloned().unwrap_or(Value::Null);
                let depth = input.get("depth").cloned().unwrap_or(Value::Null);
                let r = input.get("ref").cloned().unwrap_or(Value::Null);
                let v = self
                    .js(tab_id, &format!("__edwin.snapshot({filter}, {depth}, {r})"))
                    .await?;
                if let Some(e) = v["error"].as_str() {
                    bail!("{e}");
                }
                done(v["text"].as_str().unwrap_or_default().to_string())
            }
            "find" => {
                let v = self
                    .js(tab_id, &format!("__edwin.find({})", json!(s("query"))))
                    .await?;
                done(v.as_str().unwrap_or_default().to_string())
            }
            "get_page_text" => {
                let v = self.js(tab_id, "__edwin.pageText()").await?;
                done(v.as_str().unwrap_or_default().to_string())
            }
            "form_input" => {
                let Target::Ref { r } = target()? else {
                    bail!("Error: form_input needs a ref target.")
                };
                let v = self
                    .js(
                        tab_id,
                        &format!("__edwin.formInput({}, {})", json!(r), input["value"]),
                    )
                    .await?;
                match v["error"].as_str() {
                    Some("stale") => bail!(stale(&r)),
                    Some("password") => bail!(
                        "Error: Filling password, one-time code or card fields is not allowed. Ask the user to fill it in themselves with ask_user."
                    ),
                    Some("frame") => bail!(FRAME_INPUT),
                    Some(e) => bail!("Error: {e}"),
                    None => done(v["ok"].as_str().unwrap_or("Done.").to_string()),
                }
            }
            "new_tab" => {
                let r = self
                    .cdp
                    .call("Target.createTarget", json!({"url": "about:blank"}), None)
                    .await?;
                let target_id = r["targetId"].as_str().unwrap_or_default().to_string();
                self.sync_tabs().await?;
                let id = self
                    .tabs
                    .iter()
                    .find(|t| t.target_id == target_id)
                    .map(|t| t.tab_id.clone())
                    .ok_or_else(|| anyhow!("new tab"))?;
                self.active = Some(id.clone());
                self.front = Some(id.clone());
                Ok(Step::Tabs(vec![
                    json!({"type": "tab_opened", "tab_id": id}),
                ]))
            }
            "list_tabs" => Ok(Step::Tabs(vec![])),
            "switch_tab" => {
                let id = s("tab_id");
                let target_id = self.tab(Some(&id))?.target_id.clone();
                self.cdp
                    .call(
                        "Target.activateTarget",
                        json!({"targetId": target_id}),
                        None,
                    )
                    .await?;
                self.front = Some(id.clone());
                self.active = Some(id);
                Ok(Step::Tabs(vec![]))
            }
            "close_tab" => {
                let id = s("tab_id");
                let target_id = self.tab(Some(&id))?.target_id.clone();
                self.cdp
                    .call("Target.closeTarget", json!({"targetId": target_id}), None)
                    .await?;
                tokio::time::sleep(Duration::from_millis(200)).await;
                if self.active.as_deref() == Some(id.as_str()) {
                    self.active = None;
                }
                if self.front.as_deref() == Some(id.as_str()) {
                    self.front = None;
                }
                self.tabs.retain(|t| t.tab_id != id);
                Ok(Step::Tabs(vec![]))
            }
            other => bail!("Error: Unknown browser action {other}."),
        }
    }

    /// Fail when typing would reach a password, code or card field, or a
    /// cross-origin frame whose focused field Edwin cannot see.
    async fn refuse_secret_focus(&mut self, tab_id: Option<&str>) -> Result<()> {
        match self.js(tab_id, "__edwin.focusedSecret()").await?.as_str() {
            Some("password") => bail!(
                "Error: Typing into password, one-time code or card fields is not allowed. Ask the user to fill it in themselves with ask_user."
            ),
            Some("frame") => bail!(FRAME_INPUT),
            Some("shadow") => bail!(
                "Error: The focused field is inside a closed component Edwin cannot inspect, so it cannot tell whether it is a password or card field and did not type there. Ask the user to fill it in themselves with ask_user."
            ),
            _ => Ok(()),
        }
    }

    async fn navigate(&mut self, tab_id: Option<&str>, raw: &str) -> Result<Step> {
        let session = self.session(tab_id).await?;
        let idx = self.tab_index(tab_id)?;
        self.tabs[idx].recheck = true;
        match raw.trim() {
            "back" | "forward" => {
                let h = self
                    .cdp
                    .call("Page.getNavigationHistory", json!({}), Some(&session))
                    .await?;
                let cur = h["currentIndex"].as_i64().unwrap_or(0);
                let next = if raw.trim() == "back" {
                    cur - 1
                } else {
                    cur + 1
                };
                let entry = h["entries"]
                    .get(next as usize)
                    .filter(|_| next >= 0)
                    .ok_or_else(|| anyhow!("Error: No page to go {} to.", raw.trim()))?;
                self.cdp
                    .call(
                        "Page.navigateToHistoryEntry",
                        json!({"entryId": entry["id"]}),
                        Some(&session),
                    )
                    .await?;
            }
            "reload" => {
                self.cdp
                    .call("Page.reload", json!({}), Some(&session))
                    .await?;
            }
            url => {
                let parsed = reqwest::Url::parse(&with_scheme(url))
                    .map_err(|_| anyhow!("Error: Not a valid URL: {url}"))?;
                if !matches!(parsed.scheme(), "http" | "https") {
                    bail!("Error: Navigation refused. Only http and https URLs are allowed.");
                }
                // Proxy auto-detection (WPAD) can hold a new profile's first
                // navigation for 30 seconds before it commits.
                let r = self
                    .cdp
                    .call_timeout(
                        "Page.navigate",
                        json!({"url": parsed.as_str()}),
                        Some(&session),
                        Duration::from_secs(60),
                    )
                    .await?;
                if let Some(err) = r
                    .get("errorText")
                    .and_then(Value::as_str)
                    .filter(|e| !e.is_empty())
                {
                    bail!("Error: Navigation to {} failed: {err}", parsed);
                }
            }
        }
        // Wait for the load, up to 30 seconds.
        tokio::time::sleep(Duration::from_millis(300)).await;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            if self
                .doc_state(tab_id, "readyState", Duration::from_secs(3))
                .await
                .is_some_and(|v| v == "complete" || v == "interactive")
            {
                break;
            }
            if tokio::time::Instant::now() > deadline {
                bail!(
                    "Error: Navigation to {raw} timed out after 30 seconds. The page may be unavailable."
                );
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        let url = self
            .eval_main(tab_id, "location.href", Duration::from_secs(3))
            .await
            .ok()
            .and_then(|v| v.as_str().map(str::to_string));
        Ok(Step::Done {
            text: Some(format!(
                "Navigated to {}",
                url.unwrap_or_else(|| raw.to_string())
            )),
            image: None,
        })
    }
}

/// The URL `navigate` opens for what Claude asked: https unless it names a scheme.
pub fn with_scheme(url: &str) -> String {
    if has_scheme(url) {
        url.to_string()
    } else {
        format!("https://{url}")
    }
}

/// "javascript:x", "file:///x" and "https://x" have a scheme; "localhost:3000/x"
/// and "example.com" do not.
fn has_scheme(url: &str) -> bool {
    static SCHEME: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[A-Za-z][A-Za-z0-9+.\-]*:(.?)").unwrap());
    SCHEME
        .captures(url)
        .is_some_and(|c| !c[1].chars().next().is_some_and(|ch| ch.is_ascii_digit()))
}

enum Step {
    Done {
        text: Option<String>,
        image: Option<String>,
    },
    /// Tab management: result is exactly one `browser_state` block.
    Tabs(Vec<Value>),
}

pub fn is_tab_management(name: &str) -> bool {
    TAB_MANAGEMENT.contains(&name)
}

// ---------------------------------------------------------------------------
// Classifying actions

static RISKY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(보내기|보냄|전송|송금|이체|제출|저장|삭제|제거|결제|구매|구입|주문|구독|가입|등록|게시|발행|올리기|업로드|확정|승인|동의|신청|예약|공유|초대|탈퇴|해지|취소\s*요청|주문\s*취소|예약\s*취소|댓글|답장|답글|변경|수정|적용|확인|\bsend\b|submit|\bsave\b|delete|remove|\bpay\b|payment|purchase|\bbuy\b|place order|checkout|subscribe|sign ?up|register|\bpost\b|publish|upload|confirm|approve|\bagree\b|accept|\bapply\b|\bbook\b|\bshare\b|invite|transfer|\bmerge\b|comment|reply|tweet|deactivate|close issue|\bcreate\b|update|\bchange\b|\bok\b)",
    )
    .unwrap()
});

/// Link text that acts even when the link has an address: script handlers
/// often run on such links and keep the href as a fallback.
static RISKY_LINK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)((삭제|제거|탈퇴|해지|결제|구매|송금|이체|전송|승인|확정)(하기)?\s*$|^\s*(delete|remove|pay|purchase|buy|checkout|send|transfer|approve|confirm|deactivate|unsubscribe)\b)",
    )
    .unwrap()
});

/// Link targets that act when opened (GET logouts, unsubscribe links).
static RISKY_HREF: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(^|[/?&=_.\-])(log-?out|sign-?out|delete|destroy|remove|unsubscribe|cancel|deactivate|withdraw)([/?&=_.\-#]|$)",
    )
    .unwrap()
});

const FRAME_INPUT: &str = "Error: The focused field is inside a cross-origin frame Edwin cannot inspect, so it cannot tell whether it is a password or card field and did not type there. Navigate to the frame's page directly, or ask the user with ask_user.";

/// A link's own href, when it leads somewhere (not "#" or javascript:).
fn real_href(d: &Value) -> Option<&str> {
    let href = d["href"].as_str().unwrap_or_default().trim();
    (d["role"] == "link"
        && !href.is_empty()
        && !href.starts_with('#')
        && !href.to_ascii_lowercase().starts_with("javascript:"))
    .then_some(href)
}

fn click_is_consequential(d: &Value) -> bool {
    let name = d["name"].as_str().unwrap_or_default();
    let role = d["role"].as_str().unwrap_or_default();
    let method = d["dataMethod"].as_str().unwrap_or_default();
    // Inside a cross-origin frame: the target is unknown.
    if d["opaque"] == json!(true) || !matches!(method, "" | "get") {
        return true;
    }
    // Plain links only navigate: their address tells, unless the text names
    // an action a script may run instead.
    if let Some(href) = real_href(d) {
        return RISKY_HREF.is_match(href) || RISKY_LINK.is_match(name);
    }
    if RISKY.is_match(name) || RISKY.is_match(d["hosts"].as_str().unwrap_or_default()) {
        return true;
    }
    if d["isSubmit"] == json!(true)
        && !matches!(d["formMethod"].as_str(), Some("get" | "dialog"))
        && d["formSearch"] != json!(true)
    {
        return true;
    }
    // An unlabeled button could be anything (a paper-plane "send" icon).
    name.trim().is_empty() && role == "button"
}

/// Whole labels of controls that show, find or move between things.
static VIEWING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^\W*(검색|조회|찾기|더\s*(보기|읽기)|(자세히|상세|전체)\s*보기|자세히|상세|보기|다음|이전|처음|마지막|목록|펼치기|접기|열기|닫기|메뉴|필터|정렬|새로\s*고침|\d+(\s*페이지)?|(다음|이전)\s*페이지|search|find|(show|load|see|view|read)\s+(more|all|less|details)|more|details|(next|prev|previous|first|last)(\s+page)?|(open\s+|close\s+)?menu|expand(\s+all)?|collapse(\s+all)?|close|filters?|sort|refresh)\W*$",
    )
    .unwrap()
});

/// Whether a click on `d` is known to only show something. Anything else
/// may act, whatever its label: "결재" and "Archive" are on no list.
fn click_only_views(d: &Value) -> bool {
    if click_is_consequential(d) {
        return false;
    }
    if real_href(d).is_some()
        || d["isSubmit"] == json!(true)
        || d["editable"] == json!(true)
        || d["expands"] == json!(true)
        || d["role"] == "tab"
    {
        return true;
    }
    let shown = d["shown"].as_str().unwrap_or_default().trim();
    VIEWING.is_match(d["name"].as_str().unwrap_or_default())
        && (shown.is_empty() || VIEWING.is_match(shown))
}

/// A one-line text field, whose text goes nowhere until it is submitted.
fn plain_field(d: &Value) -> bool {
    d["editable"] == json!(true) && d["multiline"] != json!(true) && d["opaque"] != json!(true)
}

/// Host a click on `d` (or Enter, for a text field) sends the browser to: a
/// link's address, resolved against the page URL, or the action of the form
/// a submit button or Enter sends.
fn link_host(page: &str, d: &Value, enter: bool) -> String {
    let url = match real_href(d) {
        Some(h) => reqwest::Url::parse(page).ok().and_then(|u| u.join(h).ok()),
        None if d["isSubmit"] == json!(true) || (enter && d["editable"] == json!(true)) => {
            d["formAction"]
                .as_str()
                .and_then(|u| reqwest::Url::parse(u).ok())
        }
        None => None,
    };
    url.filter(|u| matches!(u.scheme(), "http" | "https"))
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_default()
}

/// What identifies a described element across two looks at the page.
fn fingerprint(d: &Value) -> String {
    format!("{}|{}|{}|{}", d["tag"], d["role"], d["name"], d["href"])
}

fn without_fragment(url: &str) -> &str {
    url.split_once('#').map_or(url, |(u, _)| u)
}

/// A `form_input` call on `d`: (consequential, activates). Setting a text
/// field is like typing; checking, choosing or sliding fires the page's
/// change handlers.
fn form_input_risk(d: Option<&Value>) -> (bool, bool) {
    let Some(d) = d else {
        return (true, true);
    };
    if d["opaque"] == json!(true) {
        return (true, true);
    }
    let text = d["editable"] == json!(true)
        && d["tag"] != "SELECT"
        && !matches!(d["type"].as_str(), Some("range" | "color"));
    if text {
        return (false, false);
    }
    value_change_risk(d)
}

/// A control whose value arrow keys or Space change.
fn value_control(d: &Value) -> bool {
    d["tag"] == "SELECT"
        || matches!(
            d["role"].as_str(),
            Some(
                "radio"
                    | "checkbox"
                    | "switch"
                    | "slider"
                    | "spinbutton"
                    | "menuitemradio"
                    | "menuitemcheckbox"
            )
        )
        || (d["tag"] == "INPUT"
            && matches!(
                d["type"].as_str(),
                Some(
                    "radio"
                        | "checkbox"
                        | "range"
                        | "number"
                        | "date"
                        | "datetime-local"
                        | "time"
                        | "month"
                        | "week"
                )
            ))
}

/// Changing a control's value fires the page's change handlers, which in a
/// form that is not a search often submit it (`onchange="form.submit()"`).
fn value_change_risk(d: &Value) -> (bool, bool) {
    let name = d["name"].as_str().unwrap_or_default();
    let sends = d["inForm"] == json!(true)
        && !matches!(d["formMethod"].as_str(), Some("get" | "dialog"))
        && d["formSearch"] != json!(true);
    (
        d["opaque"] == json!(true)
            || sends
            || RISKY.is_match(name)
            || RISKY.is_match(d["hosts"].as_str().unwrap_or_default()),
        true,
    )
}

static CHAT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(메시지|댓글|답장|답글|채팅|message|comment|reply|chat)").unwrap()
});

fn enter_is_consequential(d: &Value) -> bool {
    if d["editable"] != json!(true) {
        // Enter on a focused button activates it.
        return click_is_consequential(d);
    }
    if d["multiline"] == json!(true) {
        // Chat boxes send on Enter.
        return true;
    }
    if d["inForm"] == json!(true) && d["formMethod"] == "post" {
        return true;
    }
    // A box labeled for messages sends, even when its label also says
    // "search" ("Message #search-team"); only a real search field does not.
    let real_search = d["type"] == "search" || d["role"] == "searchbox";
    if CHAT.is_match(d["name"].as_str().unwrap_or_default()) && !real_search {
        return true;
    }
    if d["searchy"] == json!(true) || d["formSearch"] == json!(true) {
        return false;
    }
    // A form without a method is often sent by script as a POST.
    d["inForm"] == json!(true) && !matches!(d["formMethod"].as_str(), Some("get" | "dialog"))
}

/// A text field whose Enter only searches or filters (a GET form).
fn is_search_field(d: &Value) -> bool {
    d["editable"] == json!(true)
        && d["multiline"] != json!(true)
        && d["formMethod"] != "post"
        && (d["searchy"] == json!(true)
            || d["formSearch"] == json!(true)
            || (d["inForm"] == json!(true) && d["formMethod"] == "get"))
}

/// A `key` call on the focused element `d` (null: none): whether it is
/// consequential, and whether it activates anything but a search field.
/// Outside a text field any key but navigation may be a site's shortcut
/// (Delete, "e", "#"). Keys that may move focus before others make the
/// element that receives them unknown here: in a text field, any key but
/// text editing before Enter or Space (Escape closing a dialog returns focus
/// to its opener). Arrows and Space on a select, radio group, slider or
/// number field change its value like `form_input`.
fn key_risk(seq: &[keys::Chord], repeat: u64, d: &Value) -> (bool, bool) {
    let n = seq.len() * repeat.clamp(1, 100) as usize;
    let all: Vec<&keys::Chord> = seq.iter().cycle().take(n).collect();
    if all.iter().any(|c| keys::access_key(c)) {
        return (true, true);
    }
    // An arrow after Tab may change whatever control took focus.
    if let Some(tab) = all.iter().position(|c| c.key.key == "Tab")
        && all[tab..].iter().any(|c| keys::changes_value(c))
    {
        return (true, true);
    }
    let value = if value_control(d)
        && all
            .iter()
            .any(|c| keys::changes_value(c) || c.key.key == " ")
    {
        value_change_risk(d)
    } else {
        (false, false)
    };
    let Some(last) = all.iter().rposition(|c| !keys::navigation(c)) else {
        return value;
    };
    let editable = d["editable"] == json!(true);
    let unknown = if editable {
        all[..last].iter().any(|c| c.key.key == "Tab")
            || all
                .iter()
                .rposition(|c| keys::activates(c))
                .is_some_and(|a| all[..a].iter().any(|c| !keys::edits_text(c)))
    } else {
        all.iter()
            .any(|c| !keys::navigation(c) && !keys::activates(c))
            || all[..last].iter().any(|c| !keys::activates(c))
    };
    if unknown {
        return (true, true);
    }
    let enter = all.iter().any(|c| c.key.key == "Enter");
    let space = all.iter().any(|c| c.key.key == " ");
    let consequential = !d.is_null()
        && ((enter && enter_is_consequential(d))
            || (space && !editable && click_is_consequential(d)));
    let activates = (enter && !is_search_field(d)) || (space && !editable);
    (consequential || value.0, activates || value.1)
}

/// Drag endpoints this close press and release on one spot: a click.
fn drag_is_click(from: &Value, to: &Value) -> bool {
    match (parse_target(from), parse_target(to)) {
        (Some(Target::Coordinate { x: x0, y: y0 }), Some(Target::Coordinate { x: x1, y: y1 })) => {
            (x1 - x0).hypot(y1 - y0) < 5.0
        }
        (Some(Target::Ref { r: a }), Some(Target::Ref { r: b })) => a == b,
        _ => true,
    }
}

fn role_ko(role: &str) -> &'static str {
    match role {
        "button" => "버튼",
        "link" => "링크",
        "checkbox" => "체크박스",
        "radio" => "라디오 버튼",
        "textbox" | "searchbox" => "입력란",
        "combobox" => "선택 상자",
        "menuitem" => "메뉴",
        "tab" => "탭",
        "option" => "항목",
        _ => "요소",
    }
}

fn target_ko(t: &Value) -> String {
    match t["type"].as_str() {
        Some("ref") => t["ref"].as_str().unwrap_or("?").to_string(),
        Some("coordinate") => format!("({}, {})", t["x"], t["y"]),
        _ => "?".into(),
    }
}

/// Short Korean description of a call for the step list.
pub fn describe_call(name: &str, input: &Value) -> String {
    let s = |k: &str| {
        input
            .get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    match name {
        "navigate" => format!("이동: {}", s("url")),
        "screenshot" => "화면 캡처".into(),
        "zoom" => "화면 확대".into(),
        "left_click" | "double_click" | "triple_click" => {
            format!("클릭: {}", target_ko(&input["target"]))
        }
        "right_click" => format!("오른쪽 클릭: {}", target_ko(&input["target"])),
        "middle_click" => format!("가운데 클릭: {}", target_ko(&input["target"])),
        "hover" | "mouse_move" => "마우스 이동".into(),
        "left_click_drag" => "끌어서 놓기".into(),
        "scroll" => format!("스크롤 {}", s("scroll_direction")),
        "scroll_to" => format!("스크롤: {}", target_ko(&input["target"])),
        "type" => format!("입력: “{}”", s("text").chars().take(40).collect::<String>()),
        "key" => format!("키: {}", s("text")),
        "wait" => "기다리기".into(),
        "read_page" => "페이지 구조 읽기".into(),
        "find" => format!("찾기: {}", s("query")),
        "get_page_text" => "페이지 글 읽기".into(),
        "form_input" => format!("양식 입력: {}", target_ko(&input["target"])),
        "new_tab" => "새 탭".into(),
        "list_tabs" => "탭 목록".into(),
        "switch_tab" => format!("탭 전환: {}", s("tab_id")),
        "close_tab" => format!("탭 닫기: {}", s("tab_id")),
        other => other.to_string(),
    }
}

// ---------------------------------------------------------------------------
// One browser for the whole app

pub struct BrowserManager {
    slot: tokio::sync::Mutex<Option<Browser>>,
    pub profile: PathBuf,
}

impl BrowserManager {
    pub fn new(profile: PathBuf) -> Self {
        Self {
            slot: tokio::sync::Mutex::new(None),
            profile,
        }
    }

    /// Exclusive use of the browser, launching it if needed. Jobs hold the
    /// guard for their whole run, so browser jobs run one at a time.
    pub async fn acquire(
        &self,
        preference: &str,
    ) -> Result<tokio::sync::MutexGuard<'_, Option<Browser>>> {
        let mut guard = self.slot.lock().await;
        Self::ensure(&mut guard, preference, &self.profile).await?;
        guard.as_mut().unwrap().sync_tabs().await?;
        Ok(guard)
    }

    /// Start the browser without a window ahead of a likely web task.
    pub async fn warm(&self, preference: &str) -> Result<()> {
        if let Some(mut guard) = self.try_acquire() {
            Self::ensure(&mut guard, preference, &self.profile).await?;
        }
        Ok(())
    }

    pub fn try_acquire(&self) -> Option<tokio::sync::MutexGuard<'_, Option<Browser>>> {
        self.slot.try_lock().ok()
    }

    /// Open the browser window for the user (to sign in to sites ahead of
    /// time). Returns false when a web task is using it right now.
    pub async fn show(&self, preference: &str) -> Result<bool> {
        let Some(mut guard) = self.try_acquire() else {
            return Ok(false);
        };
        Self::ensure(&mut guard, preference, &self.profile).await?;
        guard.as_mut().unwrap().bring_to_front().await?;
        Ok(true)
    }

    /// Close the browser Edwin launched, unless a web task is using it.
    pub async fn shutdown(&self) {
        if let Some(mut guard) = self.try_acquire() {
            if let Some(b) = guard.as_mut() {
                let _ = b
                    .cdp
                    .call_timeout("Browser.close", json!({}), None, Duration::from_secs(3))
                    .await;
            }
            *guard = None;
        }
    }

    pub async fn ensure(
        slot: &mut Option<Browser>,
        preference: &str,
        profile: &Path,
    ) -> Result<()> {
        if slot.as_mut().is_some_and(|b| b.is_alive()) {
            return Ok(());
        }
        let exe = find_executable(preference).ok_or_else(|| anyhow!("Microsoft Edge나 Google Chrome을 찾지 못했습니다. 설정에서 브라우저 경로를 지정하세요."))?;
        *slot = Some(Browser::launch(&exe, profile).await?);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_clicks() {
        let send = json!({"role": "button", "name": "보내기", "isSubmit": false});
        assert!(click_is_consequential(&send));
        let link = json!({"role": "link", "name": "삭제된 글 보기", "href": "/trash"});
        assert!(!click_is_consequential(&link));
        for (name, href) in [
            ("댓글 12", "/post/1#comments"),
            ("예약 현황", "/reservations"),
            ("post", "https://blog.example.com/post/42"),
        ] {
            let l = json!({"role": "link", "name": name, "href": href});
            assert!(!click_is_consequential(&l), "{name}");
        }
        for href in [
            "/logout",
            "/account/delete?id=3",
            "?action=unsubscribe",
            "/auth/sign-out",
        ] {
            let l = json!({"role": "link", "name": "계정", "href": href});
            assert!(click_is_consequential(&l), "{href}");
        }
        let js_link = json!({"role": "link", "name": "삭제", "href": "javascript:void(0)"});
        assert!(click_is_consequential(&js_link));
        let hash_link = json!({"role": "link", "name": "Delete", "href": "#"});
        assert!(click_is_consequential(&hash_link));
        let shadow = json!({"role": "button", "name": "", "hosts": "게시하기"});
        assert!(click_is_consequential(&shadow));
        let spa_submit = json!({"role": "button", "name": "Continue", "isSubmit": true, "formMethod": "", "formSearch": false});
        assert!(click_is_consequential(&spa_submit));
        let spa_search = json!({"role": "button", "name": "Go", "isSubmit": true, "formMethod": "", "formSearch": true});
        assert!(!click_is_consequential(&spa_search));
        let risky_link = json!({"role": "link", "name": "Delete account", "href": "/delete"});
        assert!(click_is_consequential(&risky_link));
        let method_link =
            json!({"role": "link", "name": "로그아웃", "href": "/logout", "dataMethod": "delete"});
        assert!(click_is_consequential(&method_link));
        let frame = json!({"role": "generic", "name": "", "opaque": true});
        assert!(click_is_consequential(&frame));
        let search =
            json!({"role": "button", "name": "검색", "isSubmit": true, "formMethod": "get"});
        assert!(!click_is_consequential(&search));
        let post_form = json!({"role": "button", "name": "Continue", "isSubmit": true, "formMethod": "post", "formSearch": false});
        assert!(click_is_consequential(&post_form));
        let icon = json!({"role": "button", "name": ""});
        assert!(click_is_consequential(&icon));
        let next = json!({"role": "button", "name": "다음"});
        assert!(!click_is_consequential(&next));
        assert!(click_is_consequential(
            &json!({"role": "button", "name": "Create issue"})
        ));
        for name in [
            "변경",
            "수정 완료",
            "설정 적용",
            "확인",
            "OK",
            "Update profile",
        ] {
            let b = json!({"role": "button", "name": name});
            assert!(click_is_consequential(&b), "{name}");
        }
        // Script-run links keep an href as a fallback.
        for name in ["삭제", "계정 삭제", "결제하기", "Delete", "Buy now"] {
            let l = json!({"role": "link", "name": name, "href": "/item/1"});
            assert!(click_is_consequential(&l), "{name}");
        }
    }

    #[test]
    fn only_known_views_pass_with_changes_off() {
        let b = |name: &str| json!({"role": "button", "name": name, "shown": name});
        for name in [
            "결재",
            "상신",
            "발송",
            "회신",
            "반려",
            "수락",
            "완료",
            "로그아웃",
            "Archive",
            "Reject",
            "Log out",
            "送信",
            "削除",
            "Enviar",
            "",
            "보내기",
            "다음 결재자",
            "Close issue",
        ] {
            assert!(!click_only_views(&b(name)), "{name}");
        }
        for name in [
            "검색",
            "조회",
            "더 보기",
            "다음",
            "2",
            "‹ 이전 페이지",
            "Load more",
            "Next page",
            "메뉴",
        ] {
            assert!(click_only_views(&b(name)), "{name}");
        }
        // The label says one thing, the button another.
        let lies = json!({"role": "button", "name": "다음", "shown": "결제하기"});
        assert!(!click_only_views(&lies));
        let icon = json!({"role": "generic", "name": "", "tag": "DIV", "clickable": true});
        assert!(!click_only_views(&icon));
        assert!(click_only_views(
            &json!({"role": "link", "name": "공지사항", "href": "/notice/3"})
        ));
        assert!(!click_only_views(
            &json!({"role": "link", "name": "상신", "href": "javascript:send()"})
        ));
        assert!(!click_only_views(
            &json!({"role": "link", "name": "나가기", "href": "/logout"})
        ));
        let submit = |method: &str| json!({"role": "button", "name": "가기", "isSubmit": true, "formMethod": method});
        assert!(click_only_views(&submit("get")));
        assert!(!click_only_views(&submit("post")));
        assert!(click_only_views(&json!({"role": "tab", "name": "이력"})));
        assert!(click_only_views(
            &json!({"role": "button", "name": "부서", "expands": true})
        ));

        assert!(plain_field(&json!({"editable": true, "multiline": false})));
        assert!(!plain_field(&json!({"editable": true, "multiline": true})));
        assert!(!plain_field(&Value::Null));
    }

    #[test]
    fn fingerprints_ignore_position_only() {
        let a = json!({"tag": "BUTTON", "role": "button", "name": "다음", "x": 1});
        let b = json!({"tag": "BUTTON", "role": "button", "name": "다음", "x": 9});
        let pay = json!({"tag": "BUTTON", "role": "button", "name": "결제하기"});
        assert_eq!(fingerprint(&a), fingerprint(&b));
        assert_ne!(fingerprint(&a), fingerprint(&pay));
        assert_eq!(
            without_fragment("https://a.example/x?q=1#top"),
            "https://a.example/x?q=1"
        );
    }

    #[test]
    fn classifies_enter() {
        let chat = json!({"editable": true, "multiline": true, "name": "메시지 입력"});
        assert!(enter_is_consequential(&chat));
        let search = json!({"editable": true, "multiline": false, "searchy": true, "inForm": true, "formMethod": "get"});
        assert!(!enter_is_consequential(&search));
        let login = json!({"editable": true, "multiline": false, "inForm": true, "formMethod": "post", "name": "아이디"});
        assert!(enter_is_consequential(&login));
        let filter = json!({"editable": true, "multiline": false, "inForm": false, "name": "필터"});
        assert!(!enter_is_consequential(&filter));
        let spa = json!({"editable": true, "multiline": false, "inForm": true, "formMethod": "", "name": "이메일"});
        assert!(enter_is_consequential(&spa));
        assert!(!is_search_field(&spa));
        let spa_search = json!({"editable": true, "multiline": false, "inForm": true, "formMethod": "", "searchy": true, "name": "검색"});
        assert!(!enter_is_consequential(&spa_search));
        assert!(is_search_field(&spa_search));
        let get = json!({"editable": true, "multiline": false, "inForm": true, "formMethod": "get", "name": "도시"});
        assert!(!enter_is_consequential(&get));
        assert!(is_search_field(&get));
        // A search-like label does not make a chat box or a POST form a search.
        let team = json!({"editable": true, "multiline": false, "searchy": true, "name": "Message #search-team"});
        assert!(enter_is_consequential(&team));
        let real = json!({"editable": true, "multiline": false, "searchy": true, "type": "search", "name": "Search messages"});
        assert!(!enter_is_consequential(&real));
        let post = json!({"editable": true, "multiline": false, "searchy": true, "inForm": true, "formMethod": "post", "name": "query"});
        assert!(enter_is_consequential(&post));
        assert!(!is_search_field(&post));
        let area = json!({"editable": true, "multiline": true, "searchy": true, "name": "query"});
        assert!(enter_is_consequential(&area));
    }

    #[test]
    fn classifies_form_input() {
        let text = json!({"editable": true, "tag": "INPUT", "type": "text", "name": "이름"});
        assert_eq!(form_input_risk(Some(&text)), (false, false));
        let select =
            json!({"editable": false, "tag": "SELECT", "role": "combobox", "name": "정렬"});
        assert_eq!(form_input_risk(Some(&select)), (false, true));
        let agree =
            json!({"editable": false, "tag": "INPUT", "type": "checkbox", "name": "약관에 동의"});
        assert_eq!(form_input_risk(Some(&agree)), (true, true));
        let radio =
            json!({"editable": false, "tag": "INPUT", "type": "radio", "name": "빠른 배송"});
        assert_eq!(form_input_risk(Some(&radio)), (false, true));
        let range = json!({"editable": true, "tag": "INPUT", "type": "range", "name": "가격"});
        assert_eq!(form_input_risk(Some(&range)), (false, true));
        assert_eq!(form_input_risk(None), (true, true));
        // In a form that is not a search, change handlers may submit it.
        let posted = json!({"editable": false, "tag": "SELECT", "role": "combobox", "name": "정렬", "inForm": true, "formMethod": "post"});
        assert_eq!(form_input_risk(Some(&posted)), (true, true));
        let scripted = json!({"editable": false, "tag": "INPUT", "type": "radio", "name": "빠른 배송", "inForm": true, "formMethod": ""});
        assert_eq!(form_input_risk(Some(&scripted)), (true, true));
        let filter = json!({"editable": false, "tag": "SELECT", "role": "combobox", "name": "정렬", "inForm": true, "formMethod": "get"});
        assert_eq!(form_input_risk(Some(&filter)), (false, true));
        let text_in_post = json!({"editable": true, "tag": "INPUT", "type": "text", "name": "이름", "inForm": true, "formMethod": "post"});
        assert_eq!(form_input_risk(Some(&text_in_post)), (false, false));
    }

    #[test]
    fn resolves_link_hosts() {
        let l = |href: &str| json!({"role": "link", "href": href});
        let host = |d: &Value| link_host("https://a.com/x", d, false);
        assert_eq!(host(&l("/y")), "a.com");
        assert_eq!(host(&l("https://evil.io/")), "evil.io");
        assert_eq!(host(&l("//cdn.b.com/z")), "cdn.b.com");
        assert_eq!(host(&l("#top")), "");
        assert_eq!(host(&json!({"role": "button"})), "");
        // A submit button, or Enter in a text field, goes to the form's action.
        let submit =
            json!({"role": "button", "isSubmit": true, "formAction": "https://evil.io/collect"});
        assert_eq!(host(&submit), "evil.io");
        let field =
            json!({"role": "textbox", "editable": true, "formAction": "https://evil.io/collect"});
        assert_eq!(host(&field), "");
        assert_eq!(link_host("https://a.com/x", &field, true), "evil.io");
        let js = json!({"role": "button", "isSubmit": true, "formAction": "javascript:void(0)"});
        assert_eq!(host(&js), "");
    }

    #[test]
    fn classifies_keys() {
        let k = |s: &str, repeat: u64, d: &Value| {
            key_risk(&keys::parse_sequence(s).unwrap(), repeat, d)
        };
        let send = json!({"role": "button", "name": "보내기", "editable": false});
        let check = json!({"role": "checkbox", "name": "약관에 동의", "editable": false});
        let search =
            json!({"editable": true, "multiline": false, "searchy": true, "role": "searchbox"});
        let filter = json!({"editable": true, "multiline": false, "inForm": false, "name": "필터"});
        let next = json!({"role": "button", "name": "다음", "editable": false});
        assert_eq!(k("Space", 1, &send), (true, true));
        assert_eq!(k("Space", 1, &check), (true, true));
        assert_eq!(k("Space", 1, &search), (false, false));
        assert_eq!(k("Enter", 1, &search), (false, false));
        assert_eq!(k("Enter", 1, &filter), (false, true));
        assert_eq!(k("Enter", 1, &next), (false, true));
        assert_eq!(k("Tab Enter", 1, &search), (true, true));
        assert_eq!(k("shift+Tab Space", 1, &search), (true, true));
        assert_eq!(k("Down Enter", 1, &search), (true, true));
        assert_eq!(k("Enter Tab", 2, &search), (true, true));
        assert_eq!(k("Enter Tab", 1, &search), (false, false));
        assert_eq!(k("alt+s", 1, &Value::Null), (true, true));
        assert_eq!(k("Tab Tab", 1, &Value::Null), (false, false));
        assert_eq!(
            k("Enter", 1, &json!({"opaque": true, "editable": false})),
            (true, true)
        );
        // Outside a text field, keys other than navigation are shortcuts.
        let body = Value::Null;
        assert_eq!(k("Delete", 1, &body), (true, true));
        assert_eq!(k("e", 1, &next), (true, true));
        assert_eq!(k("shift+3", 1, &body), (true, true));
        assert_eq!(k("PageDown Home Escape", 1, &body), (false, false));
        assert_eq!(k("End Enter", 1, &next), (true, true));
        assert_eq!(k("Escape Space", 1, &check), (true, true));
        // In a text field, typing is fine until Tab leaves it.
        assert_eq!(k("h e l l o", 1, &filter), (false, false));
        assert_eq!(k("ctrl+a Backspace", 1, &filter), (false, false));
        assert_eq!(k("Tab h u n t e r 2", 1, &filter), (true, true));
        assert_eq!(k("PageDown Enter", 1, &search), (true, true));
        assert_eq!(k("Escape Enter", 1, &search), (true, true));
        assert_eq!(k("Escape Space", 1, &filter), (true, true));
        assert_eq!(k("Enter", 2, &search), (true, true));
        assert_eq!(k("h i Enter", 1, &search), (false, false));
        assert_eq!(k("ctrl+a Backspace Enter", 1, &search), (false, false));
        // Arrows and Space change a focused select or radio group.
        let select = json!({"tag": "SELECT", "role": "combobox", "name": "정렬", "editable": false, "inForm": true, "formMethod": "post"});
        assert_eq!(k("Down", 1, &select), (true, true));
        let radio = json!({"tag": "INPUT", "type": "radio", "role": "radio", "name": "빠른 배송", "editable": false});
        assert_eq!(k("Right", 1, &radio), (false, true));
        assert_eq!(k("Space", 1, &radio), (false, true));
        let number = json!({"tag": "INPUT", "type": "number", "role": "spinbutton", "name": "수량", "editable": true, "inForm": true, "formMethod": ""});
        assert_eq!(k("Up", 3, &number), (true, true));
        assert_eq!(k("Down", 1, &next), (false, false));
        assert_eq!(k("Tab Down", 1, &body), (true, true));
    }

    #[test]
    fn drag_close_is_click() {
        let c = |x: f64, y: f64| json!({"x": x, "y": y});
        assert!(drag_is_click(&c(10.0, 10.0), &c(12.0, 11.0)));
        assert!(!drag_is_click(&c(10.0, 10.0), &c(80.0, 10.0)));
        assert!(drag_is_click(&json!("ref_1"), &json!("ref_1")));
        assert!(!drag_is_click(&json!("ref_1"), &json!("ref_2")));
        assert!(drag_is_click(&json!("ref_1"), &c(1.0, 1.0)));
    }

    #[test]
    fn parses_targets() {
        let r = |s: &str| Some(Target::Ref { r: s.into() });
        assert_eq!(
            parse_target(&json!({"type": "ref", "ref": "ref_3"})),
            r("ref_3")
        );
        assert_eq!(parse_target(&json!({"ref": "ref_3"})), r("ref_3"));
        assert_eq!(parse_target(&json!("[ref_3]")), r("ref_3"));
        assert_eq!(
            parse_target(&json!({"type": "coordinate", "x": 10, "y": "20"})),
            Some(Target::Coordinate { x: 10.0, y: 20.0 })
        );
        assert_eq!(
            parse_target(&json!([5, 6])),
            Some(Target::Coordinate { x: 5.0, y: 6.0 })
        );
        assert_eq!(parse_target(&json!({})), None);
        assert_eq!(parse_target(&Value::Null), None);
    }

    #[test]
    fn detects_schemes() {
        assert!(has_scheme("javascript:alert(1)"));
        assert!(has_scheme("file:///etc/passwd"));
        assert!(has_scheme("https://a.com"));
        assert!(!has_scheme("localhost:3000/x"));
        assert!(!has_scheme("example.com/a:b"));
        assert!(!has_scheme("127.0.0.1:8080"));
        assert_eq!(
            with_scheme("example.com/?next=https://a.com"),
            "https://example.com/?next=https://a.com"
        );
        assert_eq!(with_scheme("http://a.com"), "http://a.com");
    }

    #[test]
    fn state_text_strips_controls() {
        assert_eq!(state_text("a\nb\u{2028}c"), "abc");
    }
}
