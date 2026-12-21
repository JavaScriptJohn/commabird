//! macOS menu bar mode. Leave the tray in place in both modes.
use core_graphics::{event::CGEventType, event_source::CGEventSourceStateID};
use std::cell::Cell;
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

#[derive(Clone, Copy)]
struct Handoff {
    last_change: Instant,
    input: [u32; 4],
    raised: bool,
}

thread_local! {
    // Changes and their completion callbacks run on the AppKit main thread.
    static PENDING: Cell<Option<Handoff>> = const { Cell::new(None) };
}

pub fn apply(app: &AppHandle, hidden: bool) {
    let handle = app.clone();
    if let Err(e) = app.run_on_main_thread(move || {
        if let Err(e) = change_policy(&handle, hidden) {
            crate::diag::log(&format!("dock icon: couldn't change it: {e}"));
        }
    }) {
        crate::diag::log(&format!("dock icon: couldn't schedule change: {e}"));
    }
}

/// macOS temporarily deactivates a regular app when it becomes an accessory.
/// Preserve focus across the entire switch, even if the user flips back
/// while macOS still has another application in front.
fn change_policy(app: &AppHandle, hidden: bool) -> tauri::Result<()> {
    let Some(window) = app.get_webview_window("main") else {
        return app.set_activation_policy(policy(hidden));
    };
    let focused = window.is_focused().unwrap_or(false);
    let now = Instant::now();
    let handoff = match PENDING.get() {
        Some(previous) => Handoff {
            last_change: now,
            input: if focused { input_counts() } else { previous.input },
            raised: previous.raised,
        },
        None if hidden && focused && window.is_visible().unwrap_or(false) => Handoff {
            last_change: now,
            input: input_counts(),
            raised: matches!(window.is_always_on_top(), Ok(false)) && window.set_always_on_top(true).is_ok(),
        },
        None => return app.set_activation_policy(policy(hidden)),
    };
    PENDING.set(Some(handoff));
    let result = app.set_activation_policy(policy(hidden));
    let changed = result.is_ok();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        // Asking for focus before macOS finishes deactivating is ineffective.
        tokio::time::sleep(Duration::from_millis(100)).await;
        let _ = app.run_on_main_thread(move || {
            if PENDING.get().map(|p| p.last_change) != Some(now) {
                return; // The latest toggle owns both focus and the temporary lift.
            }
            PENDING.set(None);
            if changed && now.elapsed() < Duration::from_millis(350)
                && window.is_visible().unwrap_or(false)
                && !window.is_minimized().unwrap_or(true)
                && !window.is_focused().unwrap_or(true)
                && input_counts() == handoff.input
            {
                let _ = window.set_focus();
            }
            if handoff.raised {
                let _ = window.set_always_on_top(false);
            }
        });
    });
    result
}
