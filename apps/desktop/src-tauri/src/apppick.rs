//! Choosing apps for the ignore list: the apps open right now, each with its
//! icon, and "pick a window", where a glowing frame follows the mouse from
//! window to window and a click takes that window's app. Switching apps
//! (Alt+Tab, ⌘Tab, the taskbar or Dock) picks the app switched to.
//!
//! The frame is its own small see-through window, laid exactly over the
//! window under the mouse. It catches the click, so picking never presses
//! anything in the app being picked.

use crate::config::IgnoredApp;
use base64::Engine;
use parking_lot::Mutex;
use serde::Serialize;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

/// An app, as the ignore list stores it, plus its icon.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub app: String,
    pub name: String,
    pub path: String,
    pub platform: String,
    /// A PNG data URL.
    pub icon: Option<String>,
}

/// An app found on screen, with its icon when the system hands it over
/// with the window (Linux) or the running app (Mac).
pub(crate) struct Found {
    pub app: String,
    pub name: String,
    pub path: String,
    pub pid: u32,
    pub png: Option<Vec<u8>>,
}

/// A window under the mouse, in the units the frame window is placed in
/// (physical pixels on Windows and Linux, points on a Mac).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Hit {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub pid: u32,
    /// One of CommaBird's own windows (the main window, say): nothing to pick.
    pub own: bool,
    /// Tells windows apart.
    pub key: u64,
}

const OVERLAY: &str = "picker";
/// The frame window's title; Linux tells it apart by this.
pub(crate) const OVERLAY_TITLE: &str = "CommaBird picker";
const PICK_TIMEOUT: Duration = Duration::from_secs(90);

// ---- icons ------------------------------------------------------------------

static ICON_DIR: OnceLock<PathBuf> = OnceLock::new();
/// Icons looked up so far (PNG bytes), by app id; None when an app has none.
static ICONS: Mutex<Option<HashMap<String, Option<Arc<Vec<u8>>>>>> = Mutex::new(None);

/// Where icons of ignored apps are kept, so they show while the app is closed.
pub fn init(dir: PathBuf) {
    let _ = ICON_DIR.set(dir);
}

fn icon_file(app: &str) -> Option<PathBuf> {
    let safe: String = app.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' }).collect();
    Some(ICON_DIR.get()?.join(format!("{}-{safe}.png", crate::ignore::platform())))
}

fn data_url(png: &[u8]) -> String {
    format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png))
}

fn remember(app: &str, png: Option<Vec<u8>>) -> Option<Arc<Vec<u8>>> {
    let png = png.map(Arc::new);
    ICONS.lock().get_or_insert_with(HashMap::new).insert(app.to_string(), png.clone());
    png
}

fn icon_png(app: &str, path: &str) -> Option<Arc<Vec<u8>>> {
    if let Some(hit) = ICONS.lock().as_ref().and_then(|m| m.get(app).cloned()) {
        return hit;
    }
    let png = icon_file(app).and_then(|f| std::fs::read(f).ok()).or_else(|| imp::icon(app, path));
    remember(app, png)
}

/// An app's icon as a data URL: looked up before, saved with the ignore
/// list, or read from the app itself.
pub fn icon_for(app: &str, path: &str) -> Option<String> {
    icon_png(app, path).map(|p| data_url(&p))
}

/// Saves the icons of this computer's ignored apps, so they still show
/// once the app is closed (on Linux only a running app has an icon).
pub fn save_icons(list: &[IgnoredApp]) {
    for i in list.iter().filter(|i| i.platform == crate::ignore::platform()) {
        let Some(f) = icon_file(&i.app) else { continue };
        if f.exists() {
            continue;
        }
        if let Some(png) = icon_png(&i.app, &i.path) {
            let _ = f.parent().map(std::fs::create_dir_all);
            let _ = std::fs::write(&f, png.as_slice());
        }
    }
}

fn info(f: Found) -> AppInfo {
    let icon = match f.png {
        Some(png) => remember(&f.app, Some(png)),
        None => icon_png(&f.app, &f.path),
    };
    AppInfo { app: f.app, name: f.name, path: f.path, platform: crate::ignore::platform().into(), icon: icon.map(|p| data_url(&p)) }
}

/// Apps with a window open now, front-most first, without CommaBird.
pub fn running() -> Vec<AppInfo> {
    let mut seen = std::collections::HashSet::new();
    imp::running().into_iter().filter(|f| !f.app.is_empty() && f.pid != std::process::id() && seen.insert(f.app.clone())).map(info).collect()
}

/// Encodes RGBA pixels as a PNG.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn encode_png(w: u32, h: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut wr = enc.write_header().ok()?;
        wr.write_image_data(rgba).ok()?;
    }
    Some(out)
}

// ---- pick a window ----------------------------------------------------------

/// Bumped when a pick starts or ends; a pick runs while it's unchanged.
static PICK: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Hover {
    name: String,
    icon: Option<String>,
    /// Already on the ignore list.
    already: bool,
}

/// Starts "pick a window". CommaBird's own window steps aside while you pick;
/// `ended` runs once the pick is over (picked, cancelled or timed out), and the
/// main window hears `picker:picked` with the app (or null).
pub async fn start<L, E>(app: AppHandle, list: L, ended: E) -> Result<(), String>
where
    L: Fn() -> Vec<IgnoredApp> + Send + 'static,
    E: FnOnce() + Send + 'static,
{
    let gen = PICK.fetch_add(1, Ordering::SeqCst) + 1;
    let w = match app.get_webview_window(OVERLAY) {
        Some(w) => w,
        None => WebviewWindowBuilder::new(&app, OVERLAY, WebviewUrl::App("picker.html".into()))
            .title(OVERLAY_TITLE)
            .inner_size(200.0, 120.0)
            .resizable(false)
            .decorations(false)
            .transparent(true)
            .shadow(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .focused(false)
            .focusable(false)
            .visible(false)
            // A Mac click on a window that isn't key still reaches the page.
            .accept_first_mouse(true)
            // Every CommaBird window needs the same browser arguments (WebView2).
            .additional_browser_args(
                "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --autoplay-policy=no-user-gesture-required",
            )
            .build()
            .map_err(|e| format!("Couldn't start picking: {e}"))?,
    };
    let overlay = imp::window_id(&w);
    crate::diag::log("pick a window: started");
    // Out of the way, so it hides nothing you might want to pick.
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.hide();
    }
    crate::pill::show(&app, "hint", Some(HINT.into()), false);
    std::thread::Builder::new()
        .name("commabird-pick".into())
        .spawn(move || {
            let found = run(&app, gen, overlay, list);
            hide(&app);
            // A newer pick took over: it ends things itself.
            if PICK.load(Ordering::SeqCst) != gen {
                return;
            }
            PICK.fetch_add(1, Ordering::SeqCst);
            ended();
            crate::pill::hide_after(&app, Duration::ZERO);
            let _ = app.emit_to("main", "picker:picked", found.map(info));
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.show();
                let _ = w.set_focus();
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

const HINT: &str = "Click the app CommaBird should ignore. Esc cancels.";

/// Whether "pick a window" is running (Esc then cancels it).
pub fn picking() -> bool {
    let gen = PICK.load(Ordering::SeqCst);
    gen != 0 && STOP.load(Ordering::SeqCst) != gen && RUNNING.load(Ordering::SeqCst) == gen
}

/// Stops "pick a window" without picking.
pub fn cancel() {
    STOP.store(PICK.load(Ordering::SeqCst), Ordering::SeqCst);
}

/// The frame's page saw a click: pick the window under it.
pub fn clicked() {
    CLICKED.store(PICK.load(Ordering::SeqCst), Ordering::SeqCst);
}

/// The generation whose frame was clicked (the page tells us, so even a quick
/// trackpad tap counts).
static CLICKED: AtomicU64 = AtomicU64::new(0);
/// The generation asked to stop.
static STOP: AtomicU64 = AtomicU64::new(0);
/// The generation whose loop is running.
static RUNNING: AtomicU64 = AtomicU64::new(0);

fn hide(app: &AppHandle) {
    let _ = app.emit_to(OVERLAY, "picker:hover", None::<Hover>);
    if let Some(w) = app.get_webview_window(OVERLAY) {
        crate::pill::hide_shown(&w);
    }
}

fn place(app: &AppHandle, h: &Hit) {
    let Some(w) = app.get_webview_window(OVERLAY) else { return };
    if cfg!(target_os = "macos") {
        let _ = w.set_size(tauri::LogicalSize::new(h.w, h.h));
        let _ = w.set_position(tauri::LogicalPosition::new(h.x, h.y));
    } else {
        let _ = w.set_size(tauri::PhysicalSize::new(h.w.max(1.0) as u32, h.h.max(1.0) as u32));
        let _ = w.set_position(tauri::PhysicalPosition::new(h.x as i32, h.y as i32));
    }
    if !w.is_visible().unwrap_or(false) {
        // Shown without taking focus, and (unlike the pill) not click-through:
        // the frame takes the click that picks.
        #[cfg(windows)]
        crate::pill::show_no_activate(&w);
        #[cfg(not(windows))]
        let _ = w.show();
    }
}

/// Follows the mouse until a window is picked (its app is returned), or the
/// pick is cancelled or times out (None).
fn run<L: Fn() -> Vec<IgnoredApp>>(app: &AppHandle, gen: u64, overlay: i64, list: L) -> Option<Found> {
    RUNNING.store(gen, Ordering::SeqCst);
    let live = || PICK.load(Ordering::SeqCst) == gen && STOP.load(Ordering::SeqCst) != gen;
    let Some(probe) = imp::Probe::new(overlay) else {
        crate::diag::log("pick a window: can't see the windows on this screen");
        return None;
    };
    let began = Instant::now();
    let me = std::process::id();
    // The app in front once CommaBird's window has stepped aside; switching away
    // from it picks the app switched to.
    let mut first_front: Option<Option<u32>> = None;
    // What each process is called, looked up once per pick.
    let mut apps: HashMap<u32, Option<(String, String, Option<String>)>> = HashMap::new();
    let mut shown: Option<Hit> = None;
    let mut pressed: Option<Hit> = None;
    let mut was_down = probe.pointer().is_some_and(|p| p.2);
    let mut last_at = (f64::NAN, f64::NAN);
    let mut looked = Instant::now() - Duration::from_secs(1);
    let mut front_looked = Instant::now();
    let mut hit: Option<Hit> = None;
    // Said again now and then: the frame's page may still be loading the first time.
    let mut said: Option<(Hover, Instant)> = None;
    while live() {
        if began.elapsed() > PICK_TIMEOUT {
            crate::diag::log("pick a window: timed out");
            return None;
        }
        let (x, y, down) = probe.pointer().unwrap_or((f64::NAN, f64::NAN, false));
        // Windows move and open too, so look again now and then while the mouse rests.
        if (x, y) != last_at || looked.elapsed() > Duration::from_millis(300) {
            hit = if x.is_nan() { None } else { probe.window_at(x, y).filter(|h| !h.own) };
            last_at = (x, y);
            looked = Instant::now();
        }
        if hit != shown {
            match &hit {
                Some(h) => {
                    let named = apps
                        .entry(h.pid)
                        .or_insert_with(|| {
                            imp::app_of_pid(h.pid).map(|f| {
                                let icon = info_icon(&f);
                                (f.app, f.name, icon)
                            })
                        })
                        .clone();
                    let mine = list();
                    let hover = named.map(|(id, name, icon)| Hover {
                        already: mine.iter().any(|i| i.matches(&id, crate::ignore::platform())),
                        name,
                        icon,
                    });
                    let _ = app.emit_to(OVERLAY, "picker:hover", hover.clone());
                    said = hover.map(|h| (h, Instant::now()));
                    place(app, h);
                }
                None => {
                    said = None;
                    hide(app);
                }
            }
            shown = hit.clone();
        } else if let Some((h, at)) = &mut said {
            if at.elapsed() > Duration::from_millis(500) {
                let _ = app.emit_to(OVERLAY, "picker:hover", Some(h.clone()));
                *at = Instant::now();
            }
        }
        // A click on a window picks its app (the frame takes the click itself).
        if CLICKED.swap(0, Ordering::SeqCst) == gen {
            if let Some(found) = shown.as_ref().and_then(|h| imp::app_of_pid(h.pid)) {
                crate::diag::log("pick a window: clicked");
                return Some(found);
            }
        }
        if down && !was_down {
            pressed = hit.clone();
        }
        if !down && was_down {
            if let (Some(p), Some(h)) = (pressed.take(), hit.as_ref()) {
                if p.key == h.key {
                    if let Some(found) = imp::app_of_pid(h.pid) {
                        crate::diag::log("pick a window: clicked");
                        return Some(found);
                    }
                }
            }
        }
        was_down = down;
        // Switching apps (Alt+Tab, ⌘Tab, the taskbar) picks the app switched to.
        if front_looked.elapsed() > Duration::from_millis(150) {
            front_looked = Instant::now();
            let front = imp::front_pid();
            match first_front {
                // Give the system a moment to bring something forward.
                None if began.elapsed() > Duration::from_millis(400) => first_front = Some(front),
                Some(first) if front.is_some() && front != first => {
                    let pid = front.unwrap_or(0);
                    if pid != me {
                        if let Some(found) = imp::app_of_pid(pid) {
                            crate::diag::log("pick a window: switched apps");
                            return Some(found);
                        }
                    }
                }
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(16));
    }
    if STOP.load(Ordering::SeqCst) == gen {
        crate::diag::log("pick a window: cancelled");
    }
    None
}

/// The icon to show while hovering, kept in memory only.
fn info_icon(f: &Found) -> Option<String> {
    let png = match &f.png {
        Some(p) => remember(&f.app, Some(p.clone())),
        None => icon_png(&f.app, &f.path),
    };
    png.map(|p| data_url(&p))
}

/// The process behind a window, looking through ApplicationFrameHost to the
/// Store app inside it.
#[cfg(windows)]
pub(crate) fn real_pid(hwnd: windows::Win32::Foundation::HWND) -> u32 {
    imp::real_pid(hwnd)
}

// ---- Windows ----------------------------------------------------------------

#[cfg(windows)]
mod imp {
    use super::{Found, Hit};
    use std::ffi::c_void;
    use windows::core::{BOOL, PCWSTR, PWSTR};
    use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT};
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS};
    use windows::Win32::Graphics::Gdi::{DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HGDIOBJ};
    use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
    use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
    use windows::Win32::UI::Shell::SHDefExtractIconW;
    use windows::Win32::UI::WindowsAndMessaging::*;

    const ICON: u32 = 96;

    pub fn window_id(w: &tauri::WebviewWindow) -> i64 {
        w.hwnd().map(|h| h.0 as i64).unwrap_or(0)
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    fn path_of_pid(pid: u32) -> String {
        unsafe {
            let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return String::new() };
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
            let _ = CloseHandle(process);
            if ok {
                String::from_utf16_lossy(&buf[..len as usize])
            } else {
                String::new()
            }
        }
    }

    fn stem(path: &str) -> String {
        let file = path.rsplit(['\\', '/']).next().unwrap_or(path);
        let lower = file.to_lowercase();
        lower.strip_suffix(".exe").unwrap_or(&lower).to_string()
    }

    /// The name the program gives itself ("Google Chrome" for chrome.exe).
    fn description(path: &str) -> Option<String> {
        unsafe {
            let w = wide(path);
            let size = GetFileVersionInfoSizeW(PCWSTR(w.as_ptr()), None);
            if size == 0 {
                return None;
            }
            let mut buf = vec![0u8; size as usize];
            GetFileVersionInfoW(PCWSTR(w.as_ptr()), None, size, buf.as_mut_ptr() as *mut c_void).ok()?;
            let mut langs = Vec::new();
            let mut p: *mut c_void = std::ptr::null_mut();
            let mut len = 0u32;
            let key = wide("\\VarFileInfo\\Translation");
            if VerQueryValueW(buf.as_ptr() as *const c_void, PCWSTR(key.as_ptr()), &mut p, &mut len).as_bool() && len >= 4 && !p.is_null() {
                let pair = p as *const u16;
                langs.push(format!("{:04x}{:04x}", *pair, *pair.add(1)));
            }
            langs.extend(["040904b0".to_string(), "040904e4".to_string(), "000004b0".to_string()]);
            for lang in langs {
                let key = wide(&format!("\\StringFileInfo\\{lang}\\FileDescription"));
                let mut p: *mut c_void = std::ptr::null_mut();
                let mut len = 0u32;
                if VerQueryValueW(buf.as_ptr() as *const c_void, PCWSTR(key.as_ptr()), &mut p, &mut len).as_bool() && len > 1 && !p.is_null() {
                    let s = std::slice::from_raw_parts(p as *const u16, len as usize);
                    let text = String::from_utf16_lossy(s).trim_end_matches('\0').trim().to_string();
                    if !text.is_empty() {
                        return Some(text);
                    }
                }
            }
            None
        }
    }

    fn found_of(pid: u32) -> Option<Found> {
        let path = path_of_pid(pid);
        if path.is_empty() {
            return None;
        }
        let app = stem(&path);
        let file = path.rsplit(['\\', '/']).next().unwrap_or(&path);
        let fallback = crate::frontapp::pretty(file.strip_suffix(".exe").or_else(|| file.strip_suffix(".EXE")).unwrap_or(file));
        let name = description(&path).filter(|d| d.len() <= 40).unwrap_or(fallback);
        Some(Found { app, name, path, pid, png: None })
    }

    pub fn app_of_pid(pid: u32) -> Option<Found> {
        found_of(pid)
    }

    fn pid_of(hwnd: HWND) -> u32 {
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        pid
    }

    /// Store apps (Calculator, Settings) live in a child of an
    /// ApplicationFrameHost window: the child's process is the app.
    pub fn real_pid(hwnd: HWND) -> u32 {
        let pid = pid_of(hwnd);
        if !stem(&path_of_pid(pid)).eq("applicationframehost") {
            return pid;
        }
        struct Look {
            frame: u32,
            found: u32,
        }
        unsafe extern "system" fn each(child: HWND, l: LPARAM) -> BOOL {
            let look = &mut *(l.0 as *mut Look);
            let mut pid = 0u32;
            GetWindowThreadProcessId(child, Some(&mut pid));
            if pid != 0 && pid != look.frame {
                look.found = pid;
                return false.into();
            }
            true.into()
        }
        let mut look = Look { frame: pid, found: 0 };
        unsafe {
            let _ = EnumChildWindows(Some(hwnd), Some(each), LPARAM(&mut look as *mut Look as isize));
        }
        if look.found != 0 {
            look.found
        } else {
            pid
        }
    }

    fn class_of(hwnd: HWND) -> String {
        let mut buf = [0u16; 128];
        let n = unsafe { GetClassNameW(hwnd, &mut buf) };
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }

    /// The desktop and the taskbar.
    fn shell(hwnd: HWND) -> bool {
        matches!(class_of(hwnd).as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd")
    }

    fn cloaked(hwnd: HWND) -> bool {
        let mut v = 0u32;
        unsafe { DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &mut v as *mut u32 as *mut c_void, 4).is_ok() && v != 0 }
    }

    fn bounds(hwnd: HWND) -> Option<RECT> {
        let mut r = RECT::default();
        unsafe {
            if DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut RECT as *mut c_void, std::mem::size_of::<RECT>() as u32).is_err() {
                GetWindowRect(hwnd, &mut r).ok()?;
            }
        }
        (r.right > r.left && r.bottom > r.top).then_some(r)
    }

    /// Top-level windows, top of the stack first.
    fn stack() -> Vec<HWND> {
        unsafe extern "system" fn each(hwnd: HWND, l: LPARAM) -> BOOL {
            (*(l.0 as *mut Vec<HWND>)).push(hwnd);
            true.into()
        }
        let mut out: Vec<HWND> = Vec::new();
        unsafe {
            let _ = EnumWindows(Some(each), LPARAM(&mut out as *mut Vec<HWND> as isize));
        }
        out
    }

    fn shown(hwnd: HWND) -> bool {
        unsafe { IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() && !cloaked(hwnd) }
    }

    pub struct Probe {
        overlay: isize,
        left: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY,
    }

    impl Probe {
        pub fn new(overlay: i64) -> Option<Probe> {
            let swapped = unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0;
            Some(Probe { overlay: overlay as isize, left: if swapped { VK_RBUTTON } else { VK_LBUTTON } })
        }

        pub fn pointer(&self) -> Option<(f64, f64, bool)> {
            let mut p = POINT::default();
            unsafe { GetCursorPos(&mut p).ok()? };
            let down = unsafe { GetAsyncKeyState(self.left.0 as i32) } as u16 & 0x8000 != 0;
            Some((p.x as f64, p.y as f64, down))
        }

        pub fn window_at(&self, x: f64, y: f64) -> Option<Hit> {
            let (x, y) = (x as i32, y as i32);
            let me = std::process::id();
            for hwnd in stack() {
                if hwnd.0 as isize == self.overlay || !shown(hwnd) {
                    continue;
                }
                let ex = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
                // Click-through windows (other apps' overlays) aren't what's clicked.
                if ex & WS_EX_TRANSPARENT.0 != 0 {
                    continue;
                }
                let Some(r) = bounds(hwnd) else { continue };
                if x < r.left || x >= r.right || y < r.top || y >= r.bottom {
                    continue;
                }
                if shell(hwnd) {
                    return None;
                }
                let pid = real_pid(hwnd);
                return Some(Hit {
                    x: r.left as f64,
                    y: r.top as f64,
                    w: (r.right - r.left) as f64,
                    h: (r.bottom - r.top) as f64,
                    pid,
                    own: pid == me,
                    key: hwnd.0 as u64,
                });
            }
            None
        }
    }

    /// The app in front (not the desktop or taskbar).
    pub fn front_pid() -> Option<u32> {
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd.0.is_null() || shell(hwnd) {
            return None;
        }
        Some(real_pid(hwnd)).filter(|p| *p != 0)
    }

    /// Apps with a window in the taskbar, top of the stack first.
    pub fn running() -> Vec<Found> {
        let mut out = Vec::new();
        let mut pids = std::collections::HashSet::new();
        for hwnd in stack() {
            if !shown(hwnd) || shell(hwnd) {
                continue;
            }
            let ex = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
            let owned = unsafe { GetWindow(hwnd, GW_OWNER) }.is_ok_and(|o| !o.0.is_null());
            if (ex & WS_EX_TOOLWINDOW.0 != 0 && ex & WS_EX_APPWINDOW.0 == 0) || (owned && ex & WS_EX_APPWINDOW.0 == 0) {
                continue;
            }
            if unsafe { GetWindowTextLengthW(hwnd) } == 0 {
                continue;
            }
            let pid = real_pid(hwnd);
            if pids.insert(pid) {
                if let Some(f) = found_of(pid) {
                    out.push(f);
                }
            }
        }
        out
    }

    pub fn icon(_app: &str, path: &str) -> Option<Vec<u8>> {
        if path.is_empty() {
            return None;
        }
        unsafe {
            let w = wide(path);
            let mut large = HICON::default();
            if SHDefExtractIconW(PCWSTR(w.as_ptr()), 0, 0, Some(&mut large), None, ICON).is_err() || large.is_invalid() {
                return None;
            }
            let px = rgba(large);
            let _ = DestroyIcon(large);
            let (w, h, px) = px?;
            super::encode_png(w, h, &px)
        }
    }

    /// An icon's pixels, top row first, as RGBA.
    unsafe fn rgba(icon: HICON) -> Option<(u32, u32, Vec<u8>)> {
        let mut ii = ICONINFO::default();
        GetIconInfo(icon, &mut ii).ok()?;
        let (color, mask) = (ii.hbmColor, ii.hbmMask);
        let out = (|| {
            if color.is_invalid() {
                return None;
            }
            let mut bm = BITMAP::default();
            if GetObjectW(HGDIOBJ(color.0), std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut BITMAP as *mut c_void)) == 0 {
                return None;
            }
            let (w, h) = (bm.bmWidth, bm.bmHeight);
            if w <= 0 || h <= 0 {
                return None;
            }
            let dc = GetDC(None);
            let read = |bmp: windows::Win32::Graphics::Gdi::HBITMAP| {
                let mut bi = BITMAPINFO::default();
                bi.bmiHeader = BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                };
                let mut px = vec![0u8; (w * h * 4) as usize];
                let rows = GetDIBits(dc, bmp, 0, h as u32, Some(px.as_mut_ptr() as *mut c_void), &mut bi, DIB_RGB_COLORS);
                (rows == h).then_some(px)
            };
            let px = read(color);
            // Old icons keep transparency in a separate mask instead of alpha.
            let px = px.map(|mut px| {
                if px.chunks(4).all(|p| p[3] == 0) {
                    if let Some(m) = (!mask.is_invalid()).then(|| read(mask)).flatten() {
                        for (p, m) in px.chunks_mut(4).zip(m.chunks(4)) {
                            p[3] = if m[0] == 0 { 255 } else { 0 };
                        }
                    }
                }
                for p in px.chunks_mut(4) {
                    p.swap(0, 2);
                }
                px
            });
            ReleaseDC(None, dc);
            px.map(|px| (w as u32, h as u32, px))
        })();
        if !color.is_invalid() {
            let _ = DeleteObject(HGDIOBJ(color.0));
        }
        if !mask.is_invalid() {
            let _ = DeleteObject(HGDIOBJ(mask.0));
        }
        out
    }
}

// ---- macOS ------------------------------------------------------------------

#[cfg(target_os = "macos")]
mod imp {
    use super::{Found, Hit};
    use core_foundation::array::CFArray;
    use core_foundation::base::{CFType, TCFType};
    use core_foundation::dictionary::CFDictionary;
    use core_foundation::number::CFNumber;
    use core_foundation::string::CFString;
    use core_graphics::geometry::CGRect;
    use core_graphics::window::{
        copy_window_info, kCGNullWindowID, kCGWindowBounds, kCGWindowLayer, kCGWindowListExcludeDesktopElements, kCGWindowListOptionOnScreenOnly,
        kCGWindowNumber, kCGWindowOwnerPID,
    };
    use objc2::rc::{autoreleasepool, Retained};
    use objc2::runtime::AnyObject;
    use objc2::{msg_send, AnyThread};
    use objc2_app_kit::{NSApplicationActivationPolicy, NSBitmapImageFileType, NSBitmapImageRep, NSImage, NSRunningApplication, NSWorkspace};
    use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventSourceButtonState(state: i32, button: u32) -> bool;
    }

    pub fn window_id(w: &tauri::WebviewWindow) -> i64 {
        match w.ns_window() {
            Ok(ns) if !ns.is_null() => unsafe {
                let n: isize = msg_send![&*(ns as *const AnyObject), windowNumber];
                n as i64
            },
            _ => 0,
        }
    }

    fn png_of(image: &NSImage) -> Option<Vec<u8>> {
        unsafe {
            let mut rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(128.0, 128.0));
            let cg = image.CGImageForProposedRect_context_hints(&mut rect, None, None)?;
            let rep = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &cg);
            let data = rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())?;
            Some(data.to_vec())
        }
    }

    fn found_of(app: &NSRunningApplication) -> Option<Found> {
        let id = app.bundleIdentifier()?.to_string();
        let name = app.localizedName().map(|s| s.to_string()).unwrap_or_else(|| id.clone());
        let path = app.bundleURL().and_then(|u| u.path()).map(|p| p.to_string()).unwrap_or_default();
        let png = app.icon().and_then(|i| png_of(&i));
        Some(Found { app: id.to_lowercase(), name, path, pid: app.processIdentifier() as u32, png })
    }

    pub fn app_of_pid(pid: u32) -> Option<Found> {
        autoreleasepool(|_| {
            let app = NSRunningApplication::runningApplicationWithProcessIdentifier(pid as i32)?;
            found_of(&app)
        })
    }

    /// The app in front. Clicking the desktop brings Finder forward, so
    /// Finder only counts when it has a window on screen.
    pub fn front_pid() -> Option<u32> {
        let (pid, finder) = autoreleasepool(|_| {
            let a = NSWorkspace::sharedWorkspace().frontmostApplication()?;
            let finder = a.bundleIdentifier().is_some_and(|b| b.to_string() == "com.apple.finder");
            Some((a.processIdentifier() as u32, finder))
        })?;
        if finder && !windows().iter().any(|w| w.1 == pid && w.2 == 0) {
            return None;
        }
        Some(pid)
    }

    /// On-screen windows, front first: (window number, owner, layer, bounds in points).
    fn windows() -> Vec<(i64, u32, i64, CGRect)> {
        let Some(list) = copy_window_info(kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements, kCGNullWindowID) else {
            return Vec::new();
        };
        let list: CFArray<CFDictionary<CFString, CFType>> = unsafe { CFArray::wrap_under_get_rule(list.as_concrete_TypeRef()) };
        let num = |d: &CFDictionary<CFString, CFType>, key| -> Option<i64> {
            d.find(unsafe { CFString::wrap_under_get_rule(key) }).and_then(|v| v.downcast::<CFNumber>()).and_then(|n| n.to_i64())
        };
        let mut out = Vec::new();
        for d in list.iter() {
            let (Some(n), Some(pid), Some(layer)) = (num(&d, unsafe { kCGWindowNumber }), num(&d, unsafe { kCGWindowOwnerPID }), num(&d, unsafe { kCGWindowLayer }))
            else {
                continue;
            };
            let bounds = d
                .find(unsafe { CFString::wrap_under_get_rule(kCGWindowBounds) })
                .and_then(|v| v.downcast::<CFDictionary>())
                .and_then(|b| CGRect::from_dict_representation(&b));
            if let Some(b) = bounds {
                out.push((n, pid as u32, layer, b));
            }
        }
        out
    }

    pub struct Probe {
        overlay: i64,
    }

    impl Probe {
        pub fn new(overlay: i64) -> Option<Probe> {
            Some(Probe { overlay })
        }

        pub fn pointer(&self) -> Option<(f64, f64, bool)> {
            use core_graphics::event::CGEvent;
            use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
            let src = CGEventSource::new(CGEventSourceStateID::CombinedSessionState).ok()?;
            let at = CGEvent::new(src).ok()?.location();
            let down = unsafe { CGEventSourceButtonState(0, 0) };
            Some((at.x, at.y, down))
        }

        pub fn window_at(&self, x: f64, y: f64) -> Option<Hit> {
            let me = std::process::id();
            for (n, pid, layer, b) in windows() {
                if n == self.overlay {
                    continue;
                }
                let inside = x >= b.origin.x && x < b.origin.x + b.size.width && y >= b.origin.y && y < b.origin.y + b.size.height;
                if !inside {
                    continue;
                }
                // The menu bar, Dock and floating bits sit above layer 0.
                if layer != 0 {
                    if layer >= 20 {
                        return None;
                    }
                    continue;
                }
                if b.size.width < 40.0 || b.size.height < 24.0 {
                    continue;
                }
                return Some(Hit { x: b.origin.x, y: b.origin.y, w: b.size.width, h: b.size.height, pid, own: pid == me, key: n as u64 });
            }
            None
        }
    }

    /// Apps with a Dock icon, those with windows on screen first.
    pub fn running() -> Vec<Found> {
        let order: Vec<u32> = windows().into_iter().filter(|w| w.2 == 0).map(|w| w.1).collect();
        let mut apps: Vec<(usize, Found)> = autoreleasepool(|_| {
            NSWorkspace::sharedWorkspace()
                .runningApplications()
                .iter()
                .filter(|a| a.activationPolicy() == NSApplicationActivationPolicy::Regular)
                .filter_map(|a| found_of(&a))
                .map(|f| (order.iter().position(|p| *p == f.pid).unwrap_or(usize::MAX), f))
                .collect()
        });
        apps.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.to_lowercase().cmp(&b.1.name.to_lowercase())));
        apps.into_iter().map(|(_, f)| f).collect()
    }

    pub fn icon(app: &str, path: &str) -> Option<Vec<u8>> {
        autoreleasepool(|_| {
            let ws = NSWorkspace::sharedWorkspace();
            let path = if std::path::Path::new(path).exists() {
                path.to_string()
            } else {
                ws.URLForApplicationWithBundleIdentifier(&NSString::from_str(app)).and_then(|u| u.path())?.to_string()
            };
            let image: Retained<NSImage> = ws.iconForFile(&NSString::from_str(&path));
            png_of(&image)
        })
    }
}

// ---- Linux (X11) --------------------------------------------------------------

#[cfg(target_os = "linux")]
mod imp {
    use super::{Found, Hit};
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{Atom, AtomEnum, ConnectionExt as _, KeyButMask, MapState, Window};
    use x11rb::rust_connection::RustConnection;

    const ICON: u32 = 96;

    pub fn window_id(_w: &tauri::WebviewWindow) -> i64 {
        0
    }

    struct Atoms {
        stacking: Atom,
        clients: Atom,
        pid: Atom,
        name: Atom,
        utf8: Atom,
        kind: Atom,
        desktop: Atom,
        dock: Atom,
        frame: Atom,
        icon: Atom,
    }

    pub struct Probe {
        conn: RustConnection,
        root: Window,
        a: Atoms,
    }

    fn atoms(conn: &RustConnection) -> Option<Atoms> {
        let a = |n: &str| crate::x11::atom(conn, n);
        Some(Atoms {
            stacking: a("_NET_CLIENT_LIST_STACKING")?,
            clients: a("_NET_CLIENT_LIST")?,
            pid: a("_NET_WM_PID")?,
            name: a("_NET_WM_NAME")?,
            utf8: a("UTF8_STRING")?,
            kind: a("_NET_WM_WINDOW_TYPE")?,
            desktop: a("_NET_WM_WINDOW_TYPE_DESKTOP")?,
            dock: a("_NET_WM_WINDOW_TYPE_DOCK")?,
            frame: a("_NET_FRAME_EXTENTS")?,
            icon: a("_NET_WM_ICON")?,
        })
    }

    fn open() -> Option<Probe> {
        let (conn, screen) = crate::x11::connect()?;
        let root = conn.setup().roots[screen].root;
        let a = atoms(&conn)?;
        Some(Probe { conn, root, a })
    }

    impl Probe {
        pub fn new(_overlay: i64) -> Option<Probe> {
            open()
        }

        fn longs(&self, win: Window, prop: Atom, ty: impl Into<Atom>, max: u32) -> Vec<u32> {
            self.conn
                .get_property(false, win, prop, ty, 0, max)
                .ok()
                .and_then(|c| c.reply().ok())
                .and_then(|r| r.value32().map(|v| v.collect()))
                .unwrap_or_default()
        }

        fn title(&self, win: Window) -> String {
            self.conn
                .get_property(false, win, self.a.name, self.a.utf8, 0, 256)
                .ok()
                .and_then(|c| c.reply().ok())
                .map(|r| String::from_utf8_lossy(&r.value).to_string())
                .unwrap_or_default()
        }

        fn pid(&self, win: Window) -> u32 {
            self.longs(win, self.a.pid, AtomEnum::CARDINAL, 1).first().copied().unwrap_or(0)
        }

        /// Where a window sits on screen, frame included.
        fn rect(&self, win: Window) -> Option<(i32, i32, u32, u32)> {
            let attrs = self.conn.get_window_attributes(win).ok()?.reply().ok()?;
            if attrs.map_state != MapState::VIEWABLE {
                return None;
            }
            let g = self.conn.get_geometry(win).ok()?.reply().ok()?;
            let t = self.conn.translate_coordinates(win, self.root, 0, 0).ok()?.reply().ok()?;
            let e = self.longs(win, self.a.frame, AtomEnum::CARDINAL, 4);
            let (l, r, top, b) = if e.len() == 4 { (e[0], e[1], e[2], e[3]) } else { (0, 0, 0, 0) };
            Some((t.dst_x as i32 - l as i32, t.dst_y as i32 - top as i32, g.width as u32 + l + r, g.height as u32 + top + b))
        }

        pub fn pointer(&self) -> Option<(f64, f64, bool)> {
            let p = self.conn.query_pointer(self.root).ok()?.reply().ok()?;
            Some((p.root_x as f64, p.root_y as f64, u16::from(p.mask) & u16::from(KeyButMask::BUTTON1) != 0))
        }

        pub fn window_at(&self, x: f64, y: f64) -> Option<Hit> {
            let (x, y) = (x as i32, y as i32);
            let me = std::process::id();
            let stack = self.longs(self.root, self.a.stacking, AtomEnum::WINDOW, 4096);
            for &win in stack.iter().rev() {
                let Some((wx, wy, w, h)) = self.rect(win) else { continue };
                if x < wx || y < wy || x >= wx + w as i32 || y >= wy + h as i32 {
                    continue;
                }
                let kinds = self.longs(win, self.a.kind, AtomEnum::ATOM, 16);
                if kinds.contains(&self.a.desktop) || kinds.contains(&self.a.dock) {
                    return None;
                }
                let pid = self.pid(win);
                if pid == me && self.title(win) == super::OVERLAY_TITLE {
                    continue;
                }
                return Some(Hit { x: wx as f64, y: wy as f64, w: w as f64, h: h as f64, pid, own: pid == me, key: win as u64 });
            }
            None
        }

        /// The window's own icon, the size closest to ICON (bigger preferred).
        fn icon_png(&self, win: Window) -> Option<Vec<u8>> {
            let v = self.longs(win, self.a.icon, AtomEnum::CARDINAL, 1 << 20);
            let mut best: Option<(u32, u32, usize)> = None;
            let mut i = 0;
            while i + 2 <= v.len() {
                let (w, h) = (v[i], v[i + 1]);
                let n = (w as usize) * (h as usize);
                if w == 0 || h == 0 || i + 2 + n > v.len() {
                    break;
                }
                let better = match best {
                    None => true,
                    Some((bw, _, _)) => (w >= ICON && (bw < ICON || w < bw)) || (bw < ICON && w > bw),
                };
                if better {
                    best = Some((w, h, i + 2));
                }
                i += 2 + n;
            }
            let (w, h, at) = best?;
            let mut px = Vec::with_capacity((w * h * 4) as usize);
            for &argb in &v[at..at + (w * h) as usize] {
                px.extend_from_slice(&[(argb >> 16) as u8, (argb >> 8) as u8, argb as u8, (argb >> 24) as u8]);
            }
            super::encode_png(w, h, &px)
        }

        fn found(&self, win: Window) -> Option<Found> {
            let pid = self.pid(win);
            let class = self
                .conn
                .get_property(false, win, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 256)
                .ok()
                .and_then(|c| c.reply().ok())
                .map(|r| r.value)
                .unwrap_or_default();
            let mut parts = class.split(|b| *b == 0).map(|p| String::from_utf8_lossy(p).to_string());
            let (instance, class) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
            let id = [class, instance].into_iter().find(|c| !c.is_empty()).or_else(|| crate::x11::process_name(pid))?;
            Some(Found {
                app: id.to_lowercase(),
                name: crate::frontapp::pretty(&id),
                path: path_of_pid(pid),
                pid,
                png: self.icon_png(win),
            })
        }

        /// The first window of a process, top of the stack first.
        fn window_of(&self, pid: u32) -> Option<Window> {
            let stack = self.longs(self.root, self.a.stacking, AtomEnum::WINDOW, 4096);
            stack.into_iter().rev().find(|w| self.pid(*w) == pid)
        }
    }

    fn path_of_pid(pid: u32) -> String {
        std::fs::read_link(format!("/proc/{pid}/exe")).map(|p| p.display().to_string()).unwrap_or_default()
    }

    pub fn app_of_pid(pid: u32) -> Option<Found> {
        let p = open()?;
        let w = p.window_of(pid)?;
        p.found(w)
    }

    /// The app in front (not the desktop or a panel).
    pub fn front_pid() -> Option<u32> {
        let f = crate::x11::front()?;
        let p = open()?;
        let kinds = p.longs(f.window, p.a.kind, AtomEnum::ATOM, 16);
        if kinds.contains(&p.a.desktop) || kinds.contains(&p.a.dock) {
            return None;
        }
        Some(f.pid).filter(|p| *p != 0)
    }

    /// Apps with a window, top of the stack first.
    pub fn running() -> Vec<Found> {
        let Some(p) = open() else { return Vec::new() };
        let mut list = p.longs(p.root, p.a.stacking, AtomEnum::WINDOW, 4096);
        if list.is_empty() {
            list = p.longs(p.root, p.a.clients, AtomEnum::WINDOW, 4096);
        }
        list.reverse();
        list.into_iter()
            .filter(|w| {
                let kinds = p.longs(*w, p.a.kind, AtomEnum::ATOM, 16);
                !kinds.contains(&p.a.desktop) && !kinds.contains(&p.a.dock)
            })
            .filter_map(|w| p.found(w))
            .collect()
    }

    /// Linux apps give their icon with their window, so a closed app's icon
    /// is the one saved when it was picked.
    pub fn icon(_app: &str, _path: &str) -> Option<Vec<u8>> {
        None
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
mod imp {
    use super::{Found, Hit};
    pub fn window_id(_w: &tauri::WebviewWindow) -> i64 {
        0
    }
    pub struct Probe;
    impl Probe {
        pub fn new(_overlay: i64) -> Option<Probe> {
            None
        }
        pub fn pointer(&self) -> Option<(f64, f64, bool)> {
            None
        }
        pub fn window_at(&self, _x: f64, _y: f64) -> Option<Hit> {
            None
        }
    }
    pub fn app_of_pid(_pid: u32) -> Option<Found> {
        None
    }
    pub fn front_pid() -> Option<u32> {
        None
    }
    pub fn running() -> Vec<Found> {
        Vec::new()
    }
    pub fn icon(_app: &str, _path: &str) -> Option<Vec<u8>> {
        None
    }
}
