//! Puts text where the user's cursor is: clipboard + Ctrl+V, which works in
//! virtually every Windows app (including ones that ignore synthetic typing),
//! then quietly puts the user's own clipboard back. On Linux (X11) the keys
//! go through XTEST, and terminals get Ctrl+Shift+V.

use std::thread::sleep;
use std::time::Duration;

use crate::cliptx::{Dispatch, Receipt};
use std::sync::Arc;

pub enum Stage<'a> {
    Draft,
    Final,
    /// Verify the draft and send the edit only once the new text is on
    /// the clipboard. A plain clipboard can't guarantee ownership here.
    #[cfg_attr(not(windows), allow(dead_code))]
    Replace(&'a dyn Fn() -> Dispatch),
}

/// Keep clipboard transfers serialized with their timeout callbacks. The
/// destination is checked again after waiting for the hotkey to be released.
pub fn paste_within(text: &str, restore: bool, stage: Stage<'_>, receipt: &Arc<Receipt>, ready: impl Fn() -> bool) -> Result<(), String> {
    let previous_read = match stage {
        Stage::Draft => receipt.ready_for_next(),
        Stage::Final | Stage::Replace(_) => receipt.ready_for_final(),
    };
    if !previous_read {
        return Err("The app didn't read the previous paste.".into());
    }
    // Don't take over the clipboard just to discover the talk key is
    // still down. The final check below also catches a newly held key.
    let wait_ms = match stage { Stage::Draft => 250, Stage::Final | Stage::Replace(_) => 800 };
    if !wait_for_shortcut(Key::Paste, wait_ms) {
        return Err("A modifier key was still held.".into());
    }
    let _transfer = crate::cliptx::TRANSFER.lock();
    if !ready() {
        return Err("The destination changed.".into());
    }
    if !accessibility_ok(true) {
        return Err("Allow CommaBird under Privacy & Security > Accessibility, then try again.".into());
    }
    // A restore still waiting from the last paste hands its saved clipboard
    // on: the clipboard holds that dictation now, not the user's own.
    let mut cb = arboard::Clipboard::new().map_err(|e| format!("Clipboard unavailable: {e}"))?;
    let inherited = crate::cliptx::take_pending();
    let previous = if restore { inherited.clone().or_else(|| cb.get_text().ok()) } else { None };

    if crate::cliptx::supported() {
        // A missing read also matters when the clipboard was empty or the
        // user wants to keep the dictation on it.
        let leave = previous.clone().unwrap_or_else(|| text.to_owned());
        let still_ready = || ready() && crate::cliptx::owns_promise();
        let send = || match stage {
            Stage::Replace(edit) => edit(),
            _ => send_keys(Key::Paste, &still_ready),
        };
        if let Some(dispatch) = crate::cliptx::paste(text, leave, receipt, send) {
            return paste_result(dispatch);
        }
    }

    // A plain clipboard has no read receipt. Never send a draft that
    // would immediately block all the remaining words of this dictation.
    if !matches!(stage, Stage::Final) {
        if let Some(prev) = inherited {
            crate::cliptx::restore_if_owned(&prev);
        }
        if matches!(stage, Stage::Replace(_)) {
            return Err("Couldn't prepare the replacement, so the draft was left alone.".into());
        }
        return Err("Waiting for a single paste because read confirmation is unavailable.".into());
    }
    set_text(&mut cb, text)?;
    sleep(Duration::from_millis(30));
    let dispatch = send_keys(Key::Paste, &ready);
    receipt.without_receipt(dispatch);
    if dispatch != Dispatch::Sent {
        if let Some(prev) = previous.filter(|_| cb.get_text().as_deref().is_ok_and(|s| s == text)) {
            let _ = set_text(&mut cb, &prev);
        }
        return paste_result(dispatch);
    }

    if let Some(prev) = previous {
        // Give the target app time to read the clipboard before restoring it.
        sleep(Duration::from_millis(450));
        if cb.get_text().as_deref().is_ok_and(|s| s == text) {
            let _ = set_text(&mut cb, &prev);
        }
    }
    Ok(())
}

fn paste_result(dispatch: Dispatch) -> Result<(), String> {
    match dispatch {
        Dispatch::Sent => Ok(()),
        Dispatch::Skipped => Err("The field changed or the paste shortcut was blocked.".into()),
        Dispatch::Incomplete => Err("The paste shortcut was only partially sent.".into()),
    }
}

/// Command mode: copies whatever is selected in the front app and returns it,
/// or `None` when nothing is selected. Leaves the user's clipboard as it was.
pub fn selected_text(ready: impl Fn() -> bool) -> Option<String> {
    if !wait_for_shortcut(Key::Copy, 800) { return None; }
    let _transfer = crate::cliptx::TRANSFER.lock();
    if !ready() { return None; }
    const SENTINEL: &str = "\u{2063}commabird-no-selection\u{2063}";
    crate::cliptx::settle_now();
    let mut cb = arboard::Clipboard::new().ok()?;
    let previous = cb.get_text().ok();
    set_text(&mut cb, SENTINEL).ok()?;
    sleep(Duration::from_millis(20));
    let tries = if send_keys(Key::Copy, &ready) == Dispatch::Sent { 16 } else { 0 };
    let mut got = None;
    for _ in 0..tries {
        sleep(Duration::from_millis(25));
        match cb.get_text() {
            Ok(t) if t != SENTINEL => {
                got = Some(t);
                break;
            }
            _ => {}
        }
    }
    match previous {
        Some(prev) => {
            let _ = set_text(&mut cb, &prev);
        }
        None => {
            let _ = cb.clear();
        }
    }
    got.filter(|t| !t.trim().is_empty() && ready())
}

/// Whether Shift is down right now (Shift + hotkey = command mode).
#[cfg(windows)]
pub fn shift_held() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_SHIFT};
    unsafe { (GetAsyncKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0 }
}

#[cfg(target_os = "macos")]
pub fn shift_held() -> bool {
    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn CGEventSourceFlagsState(state: i32) -> u64;
    }
    // 0 = combined session state; 0x20000 = shift.
    unsafe { CGEventSourceFlagsState(0) & 0x20000 != 0 }
}

#[cfg(target_os = "linux")]
pub fn shift_held() -> bool {
    crate::x11::shift_held()
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub fn shift_held() -> bool {
    false
}

/// Whether Ctrl, Alt, Shift or Win (Control, Option, Shift or Command on a
/// Mac) is down. A Backspace sent while one is held deletes whole words
/// (Ctrl+Backspace, Option+Delete) instead of one character.
#[cfg(windows)]
fn modifier_held() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    let held = |vk: VIRTUAL_KEY| unsafe { (GetAsyncKeyState(vk.0 as i32) as u16 & 0x8000) != 0 };
    [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN].iter().any(|k| held(*k))
}

#[cfg(target_os = "macos")]
fn modifier_held() -> bool {
    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn CGEventSourceFlagsState(state: i32) -> u64;
    }
    // Shift, Control, Option, Command.
    unsafe { CGEventSourceFlagsState(0) & (0x20000 | 0x40000 | 0x80000 | 0x100000) != 0 }
}

#[cfg(target_os = "linux")]
fn modifier_held() -> bool {
    crate::x11::ctrl_alt_shift_super_held()
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn modifier_held() -> bool {
    false
}

/// Waits up to `ms` for every modifier key to be let go. True once they are.
pub fn wait_for_modifiers_up(ms: u64) -> bool {
    let start = std::time::Instant::now();
    while modifier_held() {
        if start.elapsed() >= Duration::from_millis(ms) {
            return false;
        }
        sleep(Duration::from_millis(15));
    }
    true
}

pub fn copy(text: &str) -> Result<(), String> {
    let _transfer = crate::cliptx::TRANSFER.lock();
    crate::cliptx::take_pending();
    #[cfg(target_os = "linux")]
    if crate::x11clip::set(text, false) {
        return Ok(());
    }
    let mut cb = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    cb.set_text(text.to_string()).map_err(|e| e.to_string())
}

#[cfg(windows)]
fn set_text(cb: &mut arboard::Clipboard, text: &str) -> Result<(), String> {
    use arboard::SetExtWindows;
    // Keep dictations out of Win+V clipboard history and cloud clipboard.
    cb.set().exclude_from_history().exclude_from_cloud().text(text.to_string()).map_err(|e| e.to_string())
}

/// On X11 whoever copied must stay around to hand the text over, and
/// arboard stops when its last handle is dropped: CommaBird's own owner keeps it.
#[cfg(target_os = "linux")]
fn set_text(cb: &mut arboard::Clipboard, text: &str) -> Result<(), String> {
    if crate::x11clip::set(text, false) {
        return Ok(());
    }
    cb.set_text(text.to_string()).map_err(|e| e.to_string())
}

#[cfg(not(any(windows, target_os = "linux")))]
fn set_text(cb: &mut arboard::Clipboard, text: &str) -> Result<(), String> {
    cb.set_text(text.to_string()).map_err(|e| e.to_string())
}

#[derive(Clone, Copy)]
enum Key {
    Copy,
    Paste,
}

fn wait_for_shortcut(which: Key, wait_ms: u64) -> bool {
    let start = std::time::Instant::now();
    while shortcut_blocked(which) {
        if start.elapsed() >= Duration::from_millis(wait_ms) {
            return false;
        }
        sleep(Duration::from_millis(20));
    }
    true
}

#[cfg(windows)]
fn shortcut_blocked(which: Key) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    let held = |vk: VIRTUAL_KEY| unsafe { (GetAsyncKeyState(vk.0 as i32) as u16 & 0x8000) != 0 };
    [VK_MENU, VK_LWIN, VK_RWIN].iter().any(|k| held(*k)) || (matches!(which, Key::Paste) && held(VK_SHIFT))
}

#[cfg(target_os = "linux")]
fn shortcut_blocked(_which: Key) -> bool {
    use crate::x11;
    x11::alt_or_super_held() || (x11::shift_held() && !x11::front().is_some_and(|f| x11::is_terminal(&f)))
}

#[cfg(not(any(windows, target_os = "linux")))]
fn shortcut_blocked(_which: Key) -> bool { false }

/// Windows can accept only part of a shortcut. Only zero events is a
/// definite skip. The V key might have reached the app in a partial send.
#[cfg(any(windows, test))]
fn sent_events(sent: usize, expected: usize) -> Dispatch {
    match sent {
        0 => Dispatch::Skipped,
        n if n == expected => Dispatch::Sent,
        _ => Dispatch::Incomplete,
    }
}

#[cfg(windows)]
fn send_keys(which: Key, ready: &impl Fn() -> bool) -> Dispatch {
    windows_keys(0, Some(which), ready)
}

/// Keep the last verified backspaces and Ctrl+V in one SendInput call.
/// There must be no clipboard work or focus query between the two.
#[cfg(windows)]
fn windows_keys(erase: usize, shortcut: Option<Key>, ready: &impl Fn() -> bool) -> Dispatch {
    use windows::Win32::UI::Input::KeyboardAndMouse::*;

    fn key(vk: VIRTUAL_KEY, up: bool) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }

    if !ready() || (erase > 0 && modifier_held()) || shortcut.is_some_and(shortcut_blocked) {
        return Dispatch::Skipped;
    }
    let mut inputs = Vec::with_capacity(erase * 2 + 5);
    for _ in 0..erase {
        inputs.extend([key(VK_BACK, false), key(VK_BACK, true)]);
    }
    if let Some(which) = shortcut {
        let letter = match which {
            Key::Copy => VK_C,
            Key::Paste => VK_V,
        };
        // Shift is still down in command mode; let it go first or the app
        // sees Ctrl+Shift+C (DevTools in browsers).
        if matches!(which, Key::Copy) && shift_held() {
            inputs.push(key(VK_SHIFT, true));
        }
        inputs.extend([key(VK_CONTROL, false), key(letter, false), key(letter, true), key(VK_CONTROL, true)]);
    }
    let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    sent_events(sent as usize, inputs.len())
}

/// The keys carry Command and nothing else, whatever the user is holding.
#[cfg(target_os = "macos")]
fn send_keys(which: Key, ready: &impl Fn() -> bool) -> Dispatch {
    use core_graphics::event::{CGEvent, CGEventFlags, CGEventTapLocation};
    use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
    let key_code: u16 = match which {
        Key::Copy => 8,
        Key::Paste => 9,
    };
    let Ok(source) = CGEventSource::new(CGEventSourceStateID::HIDSystemState) else { return Dispatch::Skipped };
    let Ok(down) = CGEvent::new_keyboard_event(source.clone(), key_code, true) else { return Dispatch::Skipped };
    let Ok(up) = CGEvent::new_keyboard_event(source, key_code, false) else { return Dispatch::Skipped };
    if !ready() { return Dispatch::Skipped; }
    for ev in [down, up] {
        ev.set_flags(CGEventFlags::CGEventFlagCommand);
        ev.post(CGEventTapLocation::HID);
    }
    Dispatch::Sent
}

/// Ctrl+V or Ctrl+C, or Ctrl+Shift+V and Ctrl+Shift+C in a terminal.
#[cfg(target_os = "linux")]
fn send_keys(which: Key, ready: &impl Fn() -> bool) -> Dispatch {
    use crate::x11::{self, XK_C, XK_CONTROL_L, XK_SHIFT_L, XK_V};
    let terminal = x11::front().is_some_and(|f| x11::is_terminal(&f));
    if !ready() || x11::alt_or_super_held() {
        return Dispatch::Skipped;
    }
    // The user may already be holding the Shift that a terminal needs.
    // Leave it pressed in that case.
    let shifted = x11::shift_held();
    if shifted && !terminal { return Dispatch::Skipped; }
    let mods: &[u32] = if terminal && !shifted { &[XK_CONTROL_L, XK_SHIFT_L] } else { &[XK_CONTROL_L] };
    let key = match which { Key::Paste => XK_V, Key::Copy => XK_C };
    if x11::chord(mods, key) { Dispatch::Sent } else { Dispatch::Incomplete }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn send_keys(_which: Key, _ready: &impl Fn() -> bool) -> Dispatch {
    log::warn!("paste keystroke is not implemented on this platform");
    Dispatch::Skipped
}

#[test]
fn a_partly_sent_shortcut_is_not_a_safe_retry() {
    assert_eq!(sent_events(0, 4), Dispatch::Skipped);
    for n in 1..4 {
        assert_eq!(sent_events(n, 4), Dispatch::Incomplete);
    }
    assert_eq!(sent_events(4, 4), Dispatch::Sent);
}

/// macOS only lets apps press keys for you once they're allowed under
/// Privacy & Security > Accessibility. Asks (with the system prompt) if not.
#[cfg(target_os = "macos")]
pub fn accessibility_ok(prompt: bool) -> bool {
    use core_foundation::base::TCFType;
    use core_foundation::boolean::CFBoolean;
    use core_foundation::dictionary::CFDictionary;
    use core_foundation::string::CFString;
    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXIsProcessTrustedWithOptions(options: core_foundation::dictionary::CFDictionaryRef) -> bool;
    }
    let key = CFString::new("AXTrustedCheckOptionPrompt");
    let opts = CFDictionary::from_CFType_pairs(&[(key.as_CFType(), CFBoolean::from(prompt).as_CFType())]);
    unsafe { AXIsProcessTrustedWithOptions(opts.as_concrete_TypeRef()) }
}

#[cfg(not(target_os = "macos"))]
pub fn accessibility_ok(_prompt: bool) -> bool {
    true
}

/// One short batch, called only by edits after a fresh field and suffix
/// check. Never wait here because that would invalidate the check.
#[cfg(windows)]
pub fn erase_batch(n: usize) -> bool {
    windows_keys(n, None, &|| true) == Dispatch::Sent
}

#[cfg(windows)]
pub fn replace_batch(n: usize, last: bool, target: &crate::destination::Destination) -> Dispatch {
    windows_keys(n, last.then_some(Key::Paste), &|| target.original_target() && crate::cliptx::owns_promise())
}

#[cfg(target_os = "macos")]
pub fn erase_batch(n: usize) -> bool {
    use core_graphics::event::{CGEvent, CGEventFlags, CGEventTapLocation};
    use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
    let Ok(source) = CGEventSource::new(CGEventSourceStateID::HIDSystemState) else { return false };
    for _ in 0..n {
        if modifier_held() { return false; }
        let Ok(down) = CGEvent::new_keyboard_event(source.clone(), 51, true) else { return false };
        let Ok(up) = CGEvent::new_keyboard_event(source.clone(), 51, false) else { return false };
        for ev in [down, up] {
            ev.set_flags(CGEventFlags::CGEventFlagNull);
            ev.post(CGEventTapLocation::HID);
        }
    }
    true
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn erase_batch(_n: usize) -> bool {
    false
}

/// A game can lose focus between any two letters. Check again before
/// sending the line with Enter.
pub fn game_chat(text: &str, send: bool, target: &crate::destination::Destination) -> bool {
    if text.is_empty() || !wait_for_modifiers_up(800) || !target.current() {
        return false;
    }
    if !type_text(text, || target.same_window()) {
        return false;
    }
    if !send { return true; }
    sleep(Duration::from_millis(40));
    target.current() && !modifier_held() && press_enter()
}

/// Types text one key at a time, for apps that ignore paste (game chat).
/// Plain characters go as real key presses (with Shift where needed) so
/// games that read the keyboard directly see them; anything else is sent
/// as a Unicode character.
#[cfg(windows)]
fn type_text(text: &str, ready: impl Fn() -> bool) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    let key = |vk: u16, scan: u16, flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(vk), wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
    };
    let send = |inputs: &[INPUT]| unsafe {
        SendInput(inputs, std::mem::size_of::<INPUT>() as i32) as usize == inputs.len()
    };
    let shift_scan = unsafe { MapVirtualKeyW(VK_SHIFT.0 as u32, MAPVK_VK_TO_VSC) } as u16;
    for ch in text.chars() {
        if !ready() || modifier_held() { return false; }
        let mapped = if ch.is_ascii() && !ch.is_ascii_control() { unsafe { VkKeyScanW(ch as u16) } } else { -1 };
        let vk = (mapped as u16) & 0xff;
        let mods = ((mapped as u16) >> 8) & 0xff;
        if mapped != -1 && mods & !1 == 0 {
            let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } as u16;
            let mut seq = Vec::new();
            if mods & 1 != 0 {
                seq.push(key(VK_SHIFT.0, shift_scan, KEYBD_EVENT_FLAGS(0)));
            }
            seq.push(key(vk, scan, KEYBD_EVENT_FLAGS(0)));
            seq.push(key(vk, scan, KEYEVENTF_KEYUP));
            if mods & 1 != 0 {
                seq.push(key(VK_SHIFT.0, shift_scan, KEYEVENTF_KEYUP));
            }
            if !send(&seq) { return false; }
        } else {
            let mut units = [0u16; 2];
            for u in ch.encode_utf16(&mut units).iter() {
                if !send(&[key(0, *u, KEYEVENTF_UNICODE), key(0, *u, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP)]) { return false; }
            }
        }
        // Games read input once a frame; give each key a frame or so.
        sleep(Duration::from_millis(12));
    }
    true
}

#[cfg(windows)]
fn press_enter() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    let scan = unsafe { MapVirtualKeyW(VK_RETURN.0 as u32, MAPVK_VK_TO_VSC) } as u16;
    let key = |up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: VK_RETURN, wScan: scan, dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, time: 0, dwExtraInfo: 0 },
        },
    };
    let down = unsafe { SendInput(&[key(false)], std::mem::size_of::<INPUT>() as i32) };
    sleep(Duration::from_millis(30));
    let up = unsafe { SendInput(&[key(true)], std::mem::size_of::<INPUT>() as i32) };
    down == 1 && up == 1
}

#[cfg(target_os = "macos")]
fn type_text(text: &str, ready: impl Fn() -> bool) -> bool {
    use core_graphics::event::{CGEvent, CGEventTapLocation};
    use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
    let Ok(source) = CGEventSource::new(CGEventSourceStateID::HIDSystemState) else { return false };
    for ch in text.chars() {
        if !ready() || modifier_held() { return false; }
        let s = ch.to_string();
        for down in [true, false] {
            let Ok(ev) = CGEvent::new_keyboard_event(source.clone(), 0, down) else { return false };
            ev.set_string(&s);
            ev.post(CGEventTapLocation::HID);
        }
        sleep(Duration::from_millis(12));
    }
    true
}

#[cfg(target_os = "macos")]
fn press_enter() -> bool {
    use core_graphics::event::{CGEvent, CGEventTapLocation};
    use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
    let Ok(source) = CGEventSource::new(CGEventSourceStateID::HIDSystemState) else { return false };
    for down in [true, false] {
        let Ok(ev) = CGEvent::new_keyboard_event(source.clone(), 36, down) else { return false };
        ev.post(CGEventTapLocation::HID);
        sleep(Duration::from_millis(30));
    }
    true
}

#[cfg(target_os = "linux")]
fn type_text(text: &str, ready: impl Fn() -> bool) -> bool {
    crate::x11::type_text(text, ready)
}

#[cfg(target_os = "linux")]
fn press_enter() -> bool {
    crate::x11::tap_times(crate::x11::XK_RETURN, 1)
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn type_text(_text: &str, _ready: impl Fn() -> bool) -> bool { false }

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn press_enter() -> bool { false }
