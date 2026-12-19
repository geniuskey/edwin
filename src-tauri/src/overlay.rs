//! Desktop guide overlay: a click-through highlight ring and a guide bubble,
//! drawn over other apps without taking focus (an open Start menu or search
//! flyout closes when focus moves).

use super::AppState;
use edwin_core::model::{DesktopGuideView, ScreenRect};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

const RING: &str = "guide-ring";
const BUBBLE: &str = "guide-bubble";
pub const EVENT: &str = "desktop-guide";
/// Bubble window width in logical px: the 380 px card and room for its shadow.
const BUBBLE_W: f64 = 404.0;
/// Ring window margin around the highlight, logical px: 6 px to the border,
/// the rest for the pulse.
const RING_PAD: f64 = 18.0;
const GAP: i32 = 16;
const CORNER: i32 = 24;

static CREATING: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
pub struct Overlay {
    view: Option<DesktopGuideView>,
    /// Bubble content height in logical px, as the page measured it.
    height: f64,
    /// The user dragged the bubble: keep it there until the step changes.
    moved: bool,
}

/// Called by the job sink from any thread.
pub fn update(app: &AppHandle, view: &DesktopGuideView) {
    let Some(st) = app.try_state::<Mutex<Overlay>>() else {
        return;
    };
    {
        let mut o = st.lock().unwrap();
        if o.view
            .as_ref()
            .is_none_or(|a| a.job_id != view.job_id || a.idx != view.idx)
        {
            o.moved = false;
        }
        o.view = Some(view.clone());
    }
    let _ = app.emit_to(BUBBLE, EVENT, view);
    relayout(app);
}

/// Take the overlay down if it shows `job_id`'s guide; another guide's stays.
pub fn close(app: &AppHandle, job_id: &str) {
    let Some(st) = app.try_state::<Mutex<Overlay>>() else {
        return;
    };
    {
        let mut o = st.lock().unwrap();
        if o.view.as_ref().is_none_or(|v| v.job_id != job_id) {
            return;
        }
        o.view = None;
        o.moved = false;
    }
    relayout(app);
}

/// Windows are created on the main thread, outside any command: building one
/// inside a synchronous command deadlocks on Windows.
pub fn relayout(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || layout(&handle));
}

fn layout(app: &AppHandle) {
    let st = app.state::<Mutex<Overlay>>();
    // Building a webview pumps messages, so a queued layout can run inside
    // this one and build the same window again: build both up front, once.
    if app.get_webview_window(RING).is_none() || app.get_webview_window(BUBBLE).is_none() {
        if CREATING.swap(true, Ordering::SeqCst) {
            return;
        }
        if st.lock().unwrap().view.is_some() {
            window(app, RING);
            window(app, BUBBLE);
        }
        CREATING.store(false, Ordering::SeqCst);
    }
    let (view, height, moved) = {
        let o = st.lock().unwrap();
        (o.view.clone(), o.height, o.moved)
    };
    let Some(view) = view else {
        for label in [RING, BUBBLE] {
            if let Some(w) = app.get_webview_window(label) {
                win::hide(&w);
            }
        }
        return;
    };
    let target = view.highlight.or(view.avoid);
    let Some((work, scale)) = monitor_for(app, target) else {
        return;
    };
    let px = |v: f64| (v * scale).round() as i32;

    if let Some(h) = view.highlight {
        if let Some(w) = window(app, RING) {
            let p = px(RING_PAD);
            win::show(&w, Some((h.x - p, h.y - p)), (h.w + 2 * p, h.h + 2 * p));
        }
    } else if let Some(w) = app.get_webview_window(RING) {
        win::hide(&w);
    }

    // Wait for the page to measure itself before the first show.
    if height <= 0.0 {
        window(app, BUBBLE);
        return;
    }
    let Some(w) = window(app, BUBBLE) else {
        return;
    };
    let size = (px(BUBBLE_W), px(height).min(work.h));
    let pos = (!moved).then(|| place(work, target, size));
    win::show(&w, pos, size);
}

/// The work area (physical px) and scale of the monitor showing `r`, else the
/// primary monitor.
fn monitor_for(app: &AppHandle, r: Option<ScreenRect>) -> Option<(ScreenRect, f64)> {
    let inside = |m: &tauri::Monitor| {
        r.is_some_and(|r| {
            let (cx, cy) = (r.x + r.w / 2, r.y + r.h / 2);
            let (p, s) = (m.position(), m.size());
            cx >= p.x && cy >= p.y && cx < p.x + s.width as i32 && cy < p.y + s.height as i32
        })
    };
    let m = app
        .available_monitors()
        .ok()
        .and_then(|ms| ms.into_iter().find(inside))
        .or_else(|| app.primary_monitor().ok().flatten())?;
    let a = m.work_area();
    let work = ScreenRect {
        x: a.position.x,
        y: a.position.y,
        w: a.size.width as i32,
        h: a.size.height as i32,
    };
    Some((work, m.scale_factor()))
}

/// Bubble position: beside, then below or above `r`, never over it; else the
/// bottom-right corner of the work area.
fn place(work: ScreenRect, r: Option<ScreenRect>, (w, h): (i32, i32)) -> (i32, i32) {
    let (right, bottom) = (work.x + work.w, work.y + work.h);
    let clamp = |v: i32, lo: i32, hi: i32| v.min(hi).max(lo);
    if let Some(r) = r {
        let y = clamp(r.y, work.y, bottom - h);
        let x = clamp(r.x, work.x, right - w);
        let tries = [
            (r.x + r.w + GAP, y),
            (r.x - GAP - w, y),
            (x, r.y + r.h + GAP),
            (x, r.y - GAP - h),
        ];
        let fits = |&(x, y): &(i32, i32)| {
            let on_screen = x >= work.x && y >= work.y && x + w <= right && y + h <= bottom;
            let clear = x >= r.x + r.w || x + w <= r.x || y >= r.y + r.h || y + h <= r.y;
            on_screen && clear
        };
        if let Some(p) = tries.into_iter().find(fits) {
            return p;
        }
    }
    (right - w - CORNER, bottom - h - CORNER)
}

/// The overlay window, created hidden on first use. Main thread only.
fn window(app: &AppHandle, label: &str) -> Option<WebviewWindow> {
    if let Some(w) = app.get_webview_window(label) {
        return Some(w);
    }
    let w = WebviewWindowBuilder::new(app, label, WebviewUrl::App("guide.html".into()))
        .title("Edwin 가이드")
        .transparent(true)
        .decorations(false)
        .shadow(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .visible(false)
        .focused(false)
        // WS_EX_NOACTIVATE: clicks do not activate the window.
        .focusable(false)
        .inner_size(BUBBLE_W, 300.0)
        .build()
        .ok()?;
    if label == RING {
        let _ = w.set_ignore_cursor_events(true);
    }
    win::watch_foreground();
    Some(w)
}

/// Show and move without activation; tauri's show() would take focus.
#[cfg(windows)]
mod win {
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
    use tauri::WebviewWindow;
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    pub fn show(w: &WebviewWindow, pos: Option<(i32, i32)>, (cx, cy): (i32, i32)) {
        let Ok(hwnd) = w.hwnd() else { return };
        let hwnd = hwnd.0;
        let (x, y) = pos.unwrap_or_default();
        let mut flags = SWP_NOACTIVATE;
        if pos.is_none() {
            flags |= SWP_NOMOVE;
        }
        unsafe {
            // tao rewrites the extended style on its own changes; add ours back.
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let want = ex | (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW) as isize;
            if ex != want {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, want);
            }
            SetWindowPos(hwnd, HWND_TOPMOST, x, y, cx, cy, flags);
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
    }

    pub fn hide(w: &WebviewWindow) {
        if let Ok(hwnd) = w.hwnd() {
            unsafe { ShowWindow(hwnd.0, SW_HIDE) };
        }
    }

    /// The last window the user worked in, other than Edwin's and the shell's
    /// flyouts (Start, search), to give focus back to after a bubble click.
    static LAST: AtomicIsize = AtomicIsize::new(0);
    static HOOKED: AtomicBool = AtomicBool::new(false);

    unsafe extern "system" fn on_foreground(
        _hook: HWINEVENTHOOK,
        _event: u32,
        hwnd: HWND,
        _object: i32,
        _child: i32,
        _thread: u32,
        _time: u32,
    ) {
        unsafe {
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if hwnd.is_null() || pid == GetCurrentProcessId() {
                return;
            }
            let mut class = [0u16; 64];
            let n = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32).max(0) as usize;
            let class = String::from_utf16_lossy(&class[..n]);
            if !matches!(
                class.as_str(),
                "Windows.UI.Core.CoreWindow" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
            ) {
                LAST.store(hwnd as isize, Ordering::SeqCst);
            }
        }
    }

    /// Start following the foreground window. Main thread: the hook's
    /// callback runs on this thread's message loop.
    pub fn watch_foreground() {
        if HOOKED.swap(true, Ordering::SeqCst) {
            return;
        }
        unsafe {
            on_foreground(std::ptr::null_mut(), 0, GetForegroundWindow(), 0, 0, 0, 0);
            SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                std::ptr::null_mut(),
                Some(on_foreground),
                0,
                0,
                WINEVENT_OUTOFCONTEXT,
            );
        }
    }

    /// Give focus back to the window the user was working in. Allowed only
    /// while Edwin is in front, which a click on the bubble makes it.
    pub fn refocus() {
        let hwnd = LAST.load(Ordering::SeqCst) as HWND;
        unsafe {
            if !hwnd.is_null() && IsWindow(hwnd) != 0 {
                SetForegroundWindow(hwnd);
            }
        }
    }

    /// navigator.clipboard needs a focused document, which the bubble never is.
    pub fn copy(owner: &WebviewWindow, text: &str) -> bool {
        use windows_sys::Win32::System::DataExchange::*;
        use windows_sys::Win32::System::Memory::*;
        const CF_UNICODETEXT: u32 = 13;
        let Ok(hwnd) = owner.hwnd() else { return false };
        let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
        unsafe {
            // A null owner makes SetClipboardData fail after EmptyClipboard.
            if OpenClipboard(hwnd.0) == 0 {
                return false;
            }
            let mut ok = false;
            let mem = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2);
            if !mem.is_null() && EmptyClipboard() != 0 {
                let p = GlobalLock(mem) as *mut u16;
                if !p.is_null() {
                    std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
                    GlobalUnlock(mem);
                    ok = !SetClipboardData(CF_UNICODETEXT, mem).is_null();
                }
            }
            if !ok && !mem.is_null() {
                windows_sys::Win32::Foundation::GlobalFree(mem);
            }
            CloseClipboard();
            ok
        }
    }
}

#[cfg(not(windows))]
mod win {
    use tauri::{PhysicalPosition, PhysicalSize, WebviewWindow};

    pub fn show(w: &WebviewWindow, pos: Option<(i32, i32)>, (cx, cy): (i32, i32)) {
        if let Some((x, y)) = pos {
            let _ = w.set_position(PhysicalPosition::new(x, y));
        }
        let _ = w.set_size(PhysicalSize::new(cx as u32, cy as u32));
        let _ = w.show();
    }

    pub fn hide(w: &WebviewWindow) {
        let _ = w.hide();
    }

    pub fn copy(_owner: &WebviewWindow, _text: &str) -> bool {
        false
    }

    pub fn watch_foreground() {}

    pub fn refocus() {}
}

// ---- commands -------------------------------------------------------------

/// What the bubble shows now; the page asks once it has loaded.
#[tauri::command]
pub fn desktop_guide_view(st: tauri::State<'_, Mutex<Overlay>>) -> Option<DesktopGuideView> {
    st.lock().unwrap().view.clone()
}

/// A bubble button: "next", "prev", "open", "finish" or "close".
#[tauri::command]
pub fn desktop_guide_event(
    state: tauri::State<'_, AppState>,
    job_id: String,
    event: String,
) -> Result<(), String> {
    state.jobs.guide_event(&job_id, &event)
}

/// The bubble's content height in logical px.
#[tauri::command]
pub fn desktop_guide_fit(app: AppHandle, st: tauri::State<'_, Mutex<Overlay>>, height: f64) {
    if !height.is_finite() || height <= 0.0 {
        return;
    }
    st.lock().unwrap().height = height.ceil();
    relayout(&app);
}

/// Drag the bubble by its header (`drag`), or put it back in place.
#[tauri::command]
pub fn desktop_guide_move(app: AppHandle, st: tauri::State<'_, Mutex<Overlay>>, drag: bool) {
    st.lock().unwrap().moved = drag;
    match app.get_webview_window(BUBBLE) {
        Some(w) if drag => {
            let _ = w.start_dragging();
        }
        _ => relayout(&app),
    }
}

#[tauri::command]
pub fn desktop_guide_copy(app: AppHandle, text: String) -> Result<(), String> {
    let w = app.get_webview_window(BUBBLE).ok_or("가이드 창이 없어요")?;
    if win::copy(&w, &text) {
        Ok(())
    } else {
        Err("복사하지 못했어요".into())
    }
}

/// After a bubble button: back to the app the user was working in, so a
/// copied command can be pasted right away.
#[tauri::command]
pub fn desktop_guide_refocus() {
    win::refocus();
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: ScreenRect = ScreenRect {
        x: 0,
        y: 0,
        w: 1920,
        h: 1040,
    };
    const SIZE: (i32, i32) = (400, 300);

    fn rect(x: i32, y: i32, w: i32, h: i32) -> Option<ScreenRect> {
        Some(ScreenRect { x, y, w, h })
    }

    #[test]
    fn bubble_goes_beside_the_highlight() {
        assert_eq!(place(WORK, rect(100, 900, 50, 40), SIZE), (166, 740));
        // No room on the right: the left side.
        assert_eq!(place(WORK, rect(1700, 100, 50, 40), SIZE), (1284, 100));
    }

    #[test]
    fn bubble_goes_below_a_wide_highlight() {
        assert_eq!(place(WORK, rect(0, 50, 1920, 100), SIZE), (0, 166));
        assert_eq!(place(WORK, rect(0, 700, 1920, 100), SIZE), (0, 384));
    }

    #[test]
    fn bubble_falls_back_to_the_corner() {
        assert_eq!(place(WORK, None, SIZE), (1496, 716));
        assert_eq!(place(WORK, rect(0, 0, 1920, 1040), SIZE), (1496, 716));
    }
}
