//! macOS menu bar mode. Leave the tray in place in both modes.
use core_graphics::{event::CGEventType, event_source::CGEventSourceStateID};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tauri::{ActivationPolicy, AppHandle, Manager};

pub fn policy(hidden: bool) -> ActivationPolicy {
    if hidden {
        ActivationPolicy::Accessory
    } else {
        ActivationPolicy::Regular
    }
}

// A click or key press after the toggle means the user may have switched
// apps. Compare only system event counts, never keys, targets or text.
fn input_counts() -> [u32; 4] {
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventSourceCounterForEventType(state: CGEventSourceStateID, event: CGEventType) -> u32;
    }

    use CGEventType::{KeyDown, LeftMouseDown, OtherMouseDown, RightMouseDown};
    [KeyDown, LeftMouseDown, RightMouseDown, OtherMouseDown].map(|event| {
        // SAFETY: these are the CoreGraphics state and event enums. The
        // query takes no pointers and returns a count by value.
        unsafe { CGEventSourceCounterForEventType(CGEventSourceStateID::CombinedSessionState, event) }
    })
}

static CHANGE: AtomicUsize = AtomicUsize::new(0);

/// macOS deactivates a regular app when it becomes an accessory. Keep an
/// active settings window above the app behind it during that handoff.
pub fn apply(app: &AppHandle, hidden: bool) -> tauri::Result<()> {
    let change = CHANGE.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    let window = app.get_webview_window("main").filter(|w| {
        hidden && w.is_visible().unwrap_or(false) && !w.is_minimized().unwrap_or(true)
            && w.is_focused().unwrap_or(false)
    });
    let Some(window) = window else {
        return app.set_activation_policy(policy(hidden));
    };

    let before = input_counts();
    let started = Instant::now();
    let raised = matches!(window.is_always_on_top(), Ok(false)) && window.set_always_on_top(true).is_ok();
    let result = app.set_activation_policy(policy(hidden));
    let changed = result.is_ok();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        // Asking for focus before macOS finishes deactivating is ineffective.
        tokio::time::sleep(Duration::from_millis(100)).await;
        let _ = app.run_on_main_thread(move || {
            if changed && CHANGE.load(Ordering::Relaxed) == change
                && started.elapsed() < Duration::from_millis(350)
                && window.is_visible().unwrap_or(false)
                && !window.is_minimized().unwrap_or(true)
                && !window.is_focused().unwrap_or(true)
                && input_counts() == before
            {
                let _ = window.set_focus();
            }
            // Even a cancelled transition must undo its own temporary lift.
            if raised {
                let _ = window.set_always_on_top(false);
            }
        });
    });
    result
}
