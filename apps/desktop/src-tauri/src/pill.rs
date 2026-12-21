//! The floating pill that shows while you talk. It is a small transparent,
//! always-on-top window near the bottom of the screen you're working on. It
//! never takes focus (so the paste goes to your app) and clicks pass through
//! it, except on the pill itself: that can be dragged somewhere else, and is
//! shown there from then on. A double-click puts it back.

use crate::spot::{Area, Movable};
use serde::Serialize;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

const W: f64 = 380.0;
const H: f64 = 150.0;
const BOTTOM_GAP: f64 = 56.0;

/// Where the pill shows. Its window's centre keeps far enough from the
/// screen's edges for the pill (up to ~212 px wide, a line of words above it)
/// to stay on screen, while the see-through margin may go past the edge.
pub static SPOT: Movable = Movable::new("pill", (W, H), (112.0, 52.0, 40.0), home);

/// Bottom centre of the screen.
fn home(a: &Area) -> (f64, f64) {
    (a.x + a.width / 2.0, a.y + a.height - (H / 2.0 + BOTTOM_GAP) * a.scale)
}

/// The pill's rectangle in the window (CSS px), as the page last reported it.
static HITBOX: Mutex<[f64; 4]> = Mutex::new([0.0; 4]);
/// The pill is up (or on its way up).
static SHOWN: AtomicBool = AtomicBool::new(false);
/// A thread is watching whether the mouse is over the pill.
static WATCHING: AtomicBool = AtomicBool::new(false);

/// Bumped on every show; a delayed hide only runs if nothing was shown since.
static GENERATION: AtomicU64 = AtomicU64::new(0);
/// In game chat the pill stays hidden (a window popping up over a full-screen
/// game can knock it out of full screen); the chimes still play.
static QUIET: AtomicBool = AtomicBool::new(false);

pub fn set_quiet(quiet: bool) {
    QUIET.store(quiet, Ordering::SeqCst);
}

#[derive(Clone, Serialize)]
struct PillState {
    mode: &'static str,
    message: Option<String>,
    sound: bool,
}

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let w = WebviewWindowBuilder::new(app, "pill", WebviewUrl::App("pill.html".into()))
        .title("CommaBird")
        .inner_size(W, H)
        .resizable(false)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .focused(false)
        .focusable(false)
        .visible(false)
        // A Mac click on a window that isn't key still reaches the page (to drag).
        .accept_first_mouse(true)
        // Let the start/stop chime play without a click first.
        .additional_browser_args(
            "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --autoplay-policy=no-user-gesture-required",
        )
        .build()?;
    #[cfg(target_os = "macos")]
    {
        let w2 = w.clone();
        let _ = w.run_on_main_thread(move || mac::float_over_full_screen(&w2));
    }
    // On Linux the window only exists on screen once shown; it's set there.
    #[cfg(not(target_os = "linux"))]
    let _ = w.set_ignore_cursor_events(true);
    #[cfg(target_os = "linux")]
    let _ = w;
    Ok(())
}

pub fn show(app: &AppHandle, mode: &'static str, message: Option<String>, sound: bool) {
    GENERATION.fetch_add(1, Ordering::SeqCst);
    let _ = app.emit_to("pill", "pill:state", PillState { mode, message, sound });
    if QUIET.load(Ordering::SeqCst) {
        return;
    }
    let Some(w) = app.get_webview_window("pill") else { return };
    if w.is_visible().unwrap_or(false) {
        return;
    }
    SPOT.place(app, &w);
    SHOWN.store(true, Ordering::SeqCst);
    watch_mouse(app);
    // On a Mac the pill is a panel that floats over full-screen apps; bring
    // it up without asking it to become the key window.
    #[cfg(target_os = "macos")]
    {
        let w2 = w.clone();
        if w.run_on_main_thread(move || mac::order_front(&w2)).is_ok() {
            return;
        }
    }
    show_no_activate(&w);
}

pub fn hide_after(app: &AppHandle, after: Duration) {
    let gen = GENERATION.load(Ordering::SeqCst);
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(after);
        if GENERATION.load(Ordering::SeqCst) != gen {
            return;
        }
        let _ = app.emit_to("pill", "pill:state", PillState { mode: "hidden", message: None, sound: false });
        // Let the exit animation finish before the window disappears.
        std::thread::sleep(Duration::from_millis(220));
        if GENERATION.load(Ordering::SeqCst) == gen {
            if let Some(w) = app.get_webview_window("pill") {
                SHOWN.store(false, Ordering::SeqCst);
                SPOT.hiding(&app, &w);
                hide_shown(&w);
            }
        }
    });
}

/// While the pill is up, clicks reach it only when the mouse is over the pill
/// itself; everywhere else in its window they pass through to the app below.
fn watch_mouse(app: &AppHandle) {
    if WATCHING.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let mut through = true;
        loop {
            std::thread::sleep(Duration::from_millis(40));
            if !SHOWN.load(Ordering::SeqCst) {
                if let (false, Some(w)) = (through, app.get_webview_window("pill")) {
                    pass_clicks(&w, true);
                    through = true;
                }
                WATCHING.store(false, Ordering::SeqCst);
                // Shown again just now: keep watching, unless another thread is.
                if SHOWN.load(Ordering::SeqCst) && !WATCHING.swap(true, Ordering::SeqCst) {
                    continue;
                }
                return;
            }
            let Some(w) = app.get_webview_window("pill") else { continue };
            let over = mouse_over_pill(&app, &w);
            if over == through {
                through = !over;
                pass_clicks(&w, through);
            }
        }
    });
}

/// Whether clicks on the pill's window go through to the app below.
fn pass_clicks(w: &tauri::WebviewWindow, through: bool) {
    // On Windows the window's style is set here: Tauri's own setter would
    // also hide the pill, as the pill is shown without Tauri (so it never
    // takes focus) and Tauri still thinks it hidden.
    #[cfg(windows)]
    if let Ok(h) = w.hwnd() {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::*;
        unsafe {
            let hwnd = HWND(h.0 as _);
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let bits = (WS_EX_TRANSPARENT.0 | WS_EX_LAYERED.0) as isize;
            let new = if through { style | bits } else { style & !bits };
            if new != style {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new);
                let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_ASYNCWINDOWPOS;
                let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, flags);
            }
        }
        return;
    }
    let _ = w.set_ignore_cursor_events(through);
}

fn mouse_over_pill(app: &AppHandle, w: &tauri::WebviewWindow) -> bool {
    let [x, y, width, height] = *HITBOX.lock().unwrap_or_else(|e| e.into_inner());
    if width <= 0.0 || height <= 0.0 {
        return false;
    }
    let (Ok(p), Ok(pos), Ok(scale)) = (app.cursor_position(), w.outer_position(), w.scale_factor()) else {
        return false;
    };
    let (mx, my) = ((p.x - pos.x as f64) / scale, (p.y - pos.y as f64) / scale);
    mx >= x - 2.0 && mx <= x + width + 2.0 && my >= y - 2.0 && my <= y + height + 2.0
}

/// The page says where the pill is in the window (none while it's hidden).
#[tauri::command]
pub fn pill_hitbox(x: f64, y: f64, width: f64, height: f64) {
    *HITBOX.lock().unwrap_or_else(|e| e.into_inner()) = [x, y, width, height];
}

#[cfg(windows)]
pub(crate) fn show_no_activate(w: &tauri::WebviewWindow) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::*;
    match w.hwnd() {
        Ok(h) => unsafe {
            let hwnd = HWND(h.0 as _);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
        },
        Err(_) => {
            let _ = w.show();
        }
    }
}

/// Hides a window shown with `show_no_activate`. On Windows it must be hidden
/// the same way: Tauri never saw it shown, so its own hide does nothing, and
/// the window would stay up, see-through, until the app quits (the pill then
/// stayed click-through for good, so it could be dragged only once).
#[cfg(windows)]
pub(crate) fn hide_shown(w: &tauri::WebviewWindow) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
    match w.hwnd() {
        Ok(h) => unsafe {
            let _ = ShowWindow(HWND(h.0 as _), SW_HIDE);
        },
        Err(_) => {
            let _ = w.hide();
        }
    }
}

#[cfg(not(windows))]
pub(crate) fn hide_shown(w: &tauri::WebviewWindow) {
    let _ = w.hide();
}

#[cfg(not(windows))]
pub(crate) fn show_no_activate(w: &tauri::WebviewWindow) {
    let _ = w.show();
    // Clicks pass through (Linux can only set this on a shown window).
    #[cfg(target_os = "linux")]
    let _ = w.set_ignore_cursor_events(true);
}

#[cfg(target_os = "macos")]
pub(crate) mod mac {
    //! A Mac only lets a window into another app's full-screen Space if it is
    //! a non-activating panel that joins every Space. Tauri makes the pill
    //! (and the call card) plain windows, so each is turned into an `NSPanel`
    //! once, after it's built.

    use crate::diag;
    use objc2::runtime::{AnyClass, AnyObject, Bool, Sel};
    use objc2::{msg_send, sel};

    extern "C" {
        fn object_setClass(obj: *mut AnyObject, cls: *const AnyClass) -> *const AnyClass;
    }

    // NSWindowStyleMask / NSWindowCollectionBehavior bits and window levels.
    const NON_ACTIVATING_PANEL: usize = 1 << 7;
    const CAN_JOIN_ALL_SPACES: usize = 1 << 0;
    const STATIONARY: usize = 1 << 4;
    const IGNORES_CYCLE: usize = 1 << 6;
    const FULL_SCREEN_AUXILIARY: usize = 1 << 8;
    const STATUS_WINDOW_LEVEL: isize = 25;

    fn ns_window(w: &tauri::WebviewWindow) -> Option<&AnyObject> {
        match w.ns_window() {
            Ok(p) if !p.is_null() => Some(unsafe { &*(p as *const AnyObject) }),
            _ => None,
        }
    }

    /// Must run on the main thread.
    pub fn float_over_full_screen(w: &tauri::WebviewWindow) {
        let Some(win) = ns_window(w) else { return };
        unsafe {
            make_panel(win);
            let mask: usize = msg_send![win, styleMask];
            let _: () = msg_send![win, setStyleMask: mask | NON_ACTIVATING_PANEL];
            // Panels hide when their app isn't active, and CommaBird almost never is.
            let _: () = msg_send![win, setHidesOnDeactivate: false];
            let _: () = msg_send![win, setFloatingPanel: true];
            let _: () = msg_send![win, setCollectionBehavior: CAN_JOIN_ALL_SPACES | FULL_SCREEN_AUXILIARY | STATIONARY | IGNORES_CYCLE];
            let _: () = msg_send![win, setLevel: STATUS_WINDOW_LEVEL];
            // A style mask changed after the window was made doesn't reach the
            // window server on its own; this private call tells it.
            let prevents: Sel = sel!(_setPreventsActivation:);
            let responds: Bool = msg_send![win, respondsToSelector: prevents];
            if responds.as_bool() {
                let _: () = msg_send![win, _setPreventsActivation: true];
            }
        }
    }

    /// Swaps the window's class for `NSPanel`. Tauri's window class only adds
    /// fields after `NSWindow`'s, so this is safe as long as `NSPanel` adds
    /// none of its own; if it ever does, the pill stays a plain window.
    unsafe fn make_panel(win: &AnyObject) {
        let (Some(panel), Some(window)) = (AnyClass::get(c"NSPanel"), AnyClass::get(c"NSWindow")) else { return };
        if win.class().instance_size() < panel.instance_size() || panel.instance_size() != window.instance_size() {
            diag::log("pill: NSPanel layout differs; the pill won't show over full-screen apps");
            return;
        }
        let is_panel: Bool = msg_send![win, isKindOfClass: panel];
        if !is_panel.as_bool() {
            object_setClass(win as *const AnyObject as *mut AnyObject, panel);
        }
    }

    /// Must run on the main thread.
    pub fn order_front(w: &tauri::WebviewWindow) {
        match ns_window(w) {
            Some(win) => unsafe {
                let _: () = msg_send![win, orderFrontRegardless];
            },
            None => {
                let _ = w.show();
            }
        }
    }
}
