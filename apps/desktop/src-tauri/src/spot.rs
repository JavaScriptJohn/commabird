//! Floating windows the user can drag somewhere else (the pill, the call
//! card). Where one was dragged is kept as a fraction of the screen's work
//! area, so a corner stays a corner on any screen; a double-click glides it
//! back to where it starts out.

use crate::config::ScreenSpot;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, LogicalSize, PhysicalPosition, WebviewWindow};

/// A screen's work area and scale, in physical pixels.
pub struct Area {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub scale: f64,
}

pub struct Movable {
    label: &'static str,
    /// The window's size (logical px).
    size: (f64, f64),
    /// How far (logical px) the window's centre must stay from the screen's
    /// left/right, top and bottom edges, so what's drawn in it stays on screen.
    keep: (f64, f64, f64),
    /// Where the window's centre goes until it's dragged somewhere.
    home: fn(&Area) -> (f64, f64),
    spot: Mutex<Option<ScreenSpot>>,
    /// Bumped whenever something moves the window, so a glide stops.
    moves: AtomicU64,
    /// Dragged since it was shown; the new spot is kept when it hides.
    dragged: AtomicBool,
}

impl Movable {
    pub const fn new(label: &'static str, size: (f64, f64), keep: (f64, f64, f64), home: fn(&Area) -> (f64, f64)) -> Self {
        Movable { label, size, keep, home, spot: Mutex::new(None), moves: AtomicU64::new(0), dragged: AtomicBool::new(false) }
    }

    /// The spot saved last time, read at startup.
    pub fn set_spot(&self, spot: Option<ScreenSpot>) {
        *self.spot.lock().unwrap_or_else(|e| e.into_inner()) = spot;
    }

    /// Sizes the window and puts it at its spot (or home) on the screen the
    /// mouse is on, right away.
    pub fn place(&self, app: &AppHandle, w: &WebviewWindow) {
        self.moves.fetch_add(1, Ordering::SeqCst);
        self.dragged.store(false, Ordering::SeqCst);
        let _ = w.set_size(LogicalSize::new(self.size.0, self.size.1));
        if let Some(p) = self.position(app) {
            let _ = w.set_position(p);
        }
    }

    /// The window is going away: keep where it was dragged to, if it was.
    pub fn hiding(&self, app: &AppHandle, w: &WebviewWindow) {
        if self.dragged.swap(false, Ordering::SeqCst) {
            self.keep(app, w);
        }
    }

    fn drag_started(&self) {
        self.moves.fetch_add(1, Ordering::SeqCst);
        self.dragged.store(true, Ordering::SeqCst);
    }

    /// Windows: moves the window with the mouse until the button is let go.
    /// Windows' own drag (what the page asks for elsewhere) doesn't move a
    /// window that never takes focus until the button is let go, and the
    /// pill's click-through switching cuts it short.
    #[cfg(windows)]
    fn follow_mouse(&'static self, w: &WebviewWindow) {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
        use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetSystemMetrics, SM_SWAPBUTTON};
        let gen = self.moves.load(Ordering::SeqCst);
        let mouse = || {
            let mut p = POINT::default();
            unsafe { GetCursorPos(&mut p) }.ok().map(|_| p)
        };
        let (Ok(from), Some(start)) = (w.outer_position(), mouse()) else { return };
        let w = w.clone();
        std::thread::spawn(move || {
            // The primary button: the right one on a mouse set up left-handed.
            let button = if unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0 { VK_RBUTTON } else { VK_LBUTTON };
            let held = || unsafe { GetAsyncKeyState(button.0 as i32) } as u16 & 0x8000 != 0;
            let began = std::time::Instant::now();
            let mut at = from;
            // A glide, a new placement or another drag stops it.
            while self.moves.load(Ordering::SeqCst) == gen && began.elapsed() < Duration::from_secs(120) {
                if let Some(p) = mouse() {
                    let to = PhysicalPosition::new(from.x + p.x - start.x, from.y + p.y - start.y);
                    if to != at {
                        at = to;
                        let _ = w.set_position(to);
                    }
                }
                if !held() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(6));
            }
        });
    }

    /// Forgets the spot and glides the window home.
    fn reset(&'static self, app: &AppHandle, w: &WebviewWindow) {
        self.dragged.store(false, Ordering::SeqCst);
        self.set_spot(None);
        crate::save_window_spot(app, self.label, None);
        if let Some(to) = self.position(app) {
            self.glide(w, to);
        }
    }

    /// Top-left of the window: its spot, or home, on the screen the mouse is on.
    fn position(&self, app: &AppHandle) -> Option<PhysicalPosition<i32>> {
        let m = app
            .cursor_position()
            .ok()
            .and_then(|p| app.monitor_from_point(p.x, p.y).ok().flatten())
            .or_else(|| app.primary_monitor().ok().flatten())?;
        let wa = m.work_area();
        let a = Area {
            x: wa.position.x as f64,
            y: wa.position.y as f64,
            width: wa.size.width as f64,
            height: wa.size.height as f64,
            scale: m.scale_factor(),
        };
        let (pw, ph) = ((self.size.0 * a.scale).round(), (self.size.1 * a.scale).round());
        let (kx, ktop, kbottom) = (self.keep.0 * a.scale, self.keep.1 * a.scale, self.keep.2 * a.scale);
        let spot = *self.spot.lock().unwrap_or_else(|e| e.into_inner());
        let (cx, cy) = match spot {
            Some(s) => (
                within(a.x + s.x * a.width, a.x + kx, a.x + a.width - kx),
                within(a.y + s.y * a.height, a.y + ktop, a.y + a.height - kbottom),
            ),
            None => (self.home)(&a),
        };
        Some(PhysicalPosition::new((cx - pw / 2.0).round() as i32, (cy - ph / 2.0).round() as i32))
    }

    /// Saves where the window is now, relative to the screen it's on.
    fn keep(&self, app: &AppHandle, w: &WebviewWindow) {
        let (Ok(pos), Ok(size)) = (w.outer_position(), w.outer_size()) else { return };
        let cx = pos.x as f64 + size.width as f64 / 2.0;
        let cy = pos.y as f64 + size.height as f64 / 2.0;
        let monitor = app.monitor_from_point(cx, cy).ok().flatten().or_else(|| app.primary_monitor().ok().flatten());
        let Some(m) = monitor else { return };
        let area = m.work_area();
        if area.size.width == 0 || area.size.height == 0 {
            return;
        }
        let spot = ScreenSpot {
            x: ((cx - area.position.x as f64) / area.size.width as f64).clamp(0.0, 1.0),
            y: ((cy - area.position.y as f64) / area.size.height as f64).clamp(0.0, 1.0),
        };
        self.set_spot(Some(spot));
        crate::save_window_spot(app, self.label, Some(spot));
    }

    /// Slides the window to `to`, easing out on the same curve as the pill's
    /// own animations. A drag, a new placement or another glide stops it.
    fn glide(&'static self, w: &WebviewWindow, to: PhysicalPosition<i32>) {
        let gen = self.moves.fetch_add(1, Ordering::SeqCst) + 1;
        let Ok(from) = w.outer_position() else {
            let _ = w.set_position(to);
            return;
        };
        let (dx, dy) = ((to.x - from.x) as f64, (to.y - from.y) as f64);
        let scale = w.scale_factor().unwrap_or(1.0);
        // Longer trips take a little longer, within 260–480 ms.
        let ms = (260.0 + (dx.hypot(dy) / scale) * 0.25).min(480.0);
        let w = w.clone();
        std::thread::spawn(move || {
            let start = std::time::Instant::now();
            loop {
                if self.moves.load(Ordering::SeqCst) != gen {
                    return;
                }
                let t = (start.elapsed().as_secs_f64() * 1000.0 / ms).min(1.0);
                let e = 1.0 - (1.0 - t).powi(5);
                let p = PhysicalPosition::new(from.x + (dx * e).round() as i32, from.y + (dy * e).round() as i32);
                let _ = w.set_position(p);
                if t >= 1.0 {
                    return;
                }
                std::thread::sleep(Duration::from_millis(8));
            }
        });
    }
}

/// `v` kept between `lo` and `hi` (the middle, on a screen too small for both).
fn within(v: f64, lo: f64, hi: f64) -> f64 {
    if lo > hi {
        (lo + hi) / 2.0
    } else {
        v.max(lo).min(hi)
    }
}

fn movable(label: &str) -> Option<&'static Movable> {
    match label {
        "pill" => Some(&crate::pill::SPOT),
        "callcard" => Some(&crate::callcard::SPOT),
        _ => None,
    }
}

/// The user started dragging the window this page is in. On Windows the
/// window is moved from here; elsewhere the page asks the system to drag it.
#[tauri::command]
pub fn spot_drag_start(window: WebviewWindow) {
    if let Some(m) = movable(window.label()) {
        m.drag_started();
        #[cfg(windows)]
        m.follow_mouse(&window);
    }
}

/// Double-click: the window glides back to where it starts out.
#[tauri::command]
pub fn spot_reset(app: AppHandle, window: WebviewWindow) {
    if let Some(m) = movable(window.label()) {
        m.reset(&app, &window);
    }
}
