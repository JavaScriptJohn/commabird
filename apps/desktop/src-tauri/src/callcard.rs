//! The small card in the corner that offers to record a call when a call
//! app starts using the mic ("Discord is using your mic. Record this
//! call?"), and says when a call was saved. It floats over everything but
//! never takes focus from the call. It can be dragged somewhere else, and
//! shows there from then on; a double-click glides it back.

use crate::spot::{Area, Movable};
use serde::Serialize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

const LABEL: &str = "callcard";
const W: f64 = 360.0;
// Linux's web view won't go below 200 px tall; the page keeps the card at
// the window's bottom edge (top on a Mac) whatever the window's height.
const H: f64 = if cfg!(target_os = "linux") { 200.0 } else { 140.0 };
const MARGIN: f64 = 16.0;

/// Where the card shows; the whole card stays on screen.
pub static SPOT: Movable = Movable::new(LABEL, (W, H), (W / 2.0 - 8.0, H / 2.0 - 8.0, H / 2.0 - 8.0), home);

/// Top right of the screen on a Mac (where notifications show), bottom right
/// above the taskbar elsewhere.
fn home(a: &Area) -> (f64, f64) {
    let (half_w, half_h, gap) = (W / 2.0 * a.scale, H / 2.0 * a.scale, MARGIN * a.scale);
    let x = a.x + a.width - gap - half_w;
    let y = if cfg!(target_os = "macos") { a.y + gap + half_h } else { a.y + a.height - gap - half_h };
    (x, y)
}

/// Bumped on every show; a delayed hide only runs if nothing was shown since.
static GENERATION: AtomicU64 = AtomicU64::new(0);
/// The card showing, for a page that loads after it was sent.
static CURRENT: Mutex<Option<Card>> = Mutex::new(None);

#[derive(Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Card {
    /// A call app started using the mic.
    Offer { app: String },
    /// Recording started from the card.
    #[serde(rename_all = "camelCase")]
    Recording { app: String, auto_stop: bool },
    /// A call was saved (after it was stopped by its end).
    Saved { id: String, title: String, lines: usize },
    /// Recording couldn't start (a key missing, no mic), or a call that
    /// stopped by itself couldn't be saved.
    Problem { title: String, message: String },
    Hidden,
}

fn window(app: &AppHandle) -> Option<tauri::WebviewWindow> {
    if let Some(w) = app.get_webview_window(LABEL) {
        return Some(w);
    }
    WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("callcard.html".into()))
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
        // A Mac click on a window that isn't key still reaches the page.
        .accept_first_mouse(true)
        // Every CommaBird window needs the same browser arguments (WebView2).
        .additional_browser_args(
            "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --autoplay-policy=no-user-gesture-required",
        )
        .build()
        .map_err(|e| crate::diag::log(&format!("call card: {e}")))
        .ok()
        .inspect(|w| {
            // Floats over full-screen apps too, as the pill does.
            #[cfg(target_os = "macos")]
            {
                let w2 = w.clone();
                let _ = w.run_on_main_thread(move || crate::pill::mac::float_over_full_screen(&w2));
            }
            #[cfg(not(target_os = "macos"))]
            let _ = w;
        })
}

/// Shows the card, and hides it again after `for_secs`.
pub fn show(app: &AppHandle, card: Card, for_secs: u64) {
    let gen = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    *CURRENT.lock().unwrap_or_else(|e| e.into_inner()) = Some(card);
    let Some(w) = window(app) else { return };
    // A page just made needs a moment to start listening.
    let first = !w.is_visible().unwrap_or(false);
    // Placed when it comes up, not when an already-showing card changes (it
    // may have just been dragged).
    if first {
        SPOT.place(app, &w);
    }
    let app2 = app.clone();
    std::thread::spawn(move || {
        if first {
            std::thread::sleep(Duration::from_millis(250));
        }
        if GENERATION.load(Ordering::SeqCst) != gen {
            return;
        }
        // The card as it is now: a saved call may have been renamed meanwhile.
        let _ = app2.emit_to(LABEL, "callcard:show", current());
        // Shown without taking focus from the call (Linux: as is; its
        // click-through pill helper would make the buttons unclickable).
        #[cfg(windows)]
        crate::pill::show_no_activate(&w);
        #[cfg(target_os = "macos")]
        {
            let w2 = w.clone();
            if w.run_on_main_thread(move || crate::pill::mac::order_front(&w2)).is_err() {
                let _ = w.show();
            }
        }
        #[cfg(target_os = "linux")]
        let _ = w.show();
        std::thread::sleep(Duration::from_secs(for_secs));
        if GENERATION.load(Ordering::SeqCst) == gen {
            hide(&app2);
        }
    });
}

/// A saved call's card takes the call's new name (its summary named it),
/// if it's still showing.
pub fn retitle(app: &AppHandle, id: &str, title: &str) {
    let mut current = CURRENT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(Card::Saved { id: shown, title: t, .. }) = current.as_mut() {
        if shown == id {
            *t = title.to_string();
            let _ = app.emit_to(LABEL, "callcard:show", current.clone());
        }
    }
}

/// The card showing now (the page asks when it loads).
pub fn current() -> Card {
    CURRENT.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or(Card::Hidden)
}

pub fn hide(app: &AppHandle) {
    GENERATION.fetch_add(1, Ordering::SeqCst);
    *CURRENT.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let _ = app.emit_to(LABEL, "callcard:show", Card::Hidden);
    let app = app.clone();
    std::thread::spawn(move || {
        // Let the exit animation finish before the window disappears.
        std::thread::sleep(Duration::from_millis(220));
        if let Some(w) = app.get_webview_window(LABEL) {
            SPOT.hiding(&app, &w);
            crate::pill::hide_shown(&w);
        }
    });
}
