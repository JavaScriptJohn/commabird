//! Single-key hotkeys (Right Ctrl, Right Alt, Caps Lock, F-keys...).
//!
//! `RegisterHotKey` can't bind a modifier on its own, so this uses a
//! low-level keyboard hook. For a modifier (Right Ctrl, Right Alt) the key
//! still reaches apps, and pressing any other key while it's held counts as a
//! shortcut such as Right Ctrl+C rather than dictation (`Chord`). Other keys
//! (Caps Lock, F-keys) are swallowed so Caps Lock doesn't toggle.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::OnceLock;

pub use crate::keylogic::KeyEvent;

/// Names accepted in settings (CommaBird names or `KeyboardEvent.code` values),
/// with their Windows virtual-key codes. Every key works except Esc, which
/// cancels a dictation.
pub fn vk_for(name: &str) -> Option<u32> {
    let vk = match name {
        "LeftCtrl" | "ControlLeft" => 0xA2,
        "RightCtrl" | "ControlRight" => 0xA3,
        "LeftAlt" | "AltLeft" => 0xA4,
        "RightAlt" | "AltRight" => 0xA5,
        "LeftShift" | "ShiftLeft" => 0xA0,
        "RightShift" | "ShiftRight" => 0xA1,
        "LeftWin" | "MetaLeft" => 0x5B,
        "RightWin" | "MetaRight" => 0x5C,
        // Not a Windows key: the Mac's Fn / globe key.
        "Fn" => FN_KEY,
        "CapsLock" => 0x14,
        "ScrollLock" => 0x91,
        "NumLock" => 0x90,
        "Pause" => 0x13,
        "PrintScreen" => 0x2C,
        "Insert" => 0x2D,
        "Delete" => 0x2E,
        "Home" => 0x24,
        "End" => 0x23,
        "PageUp" => 0x21,
        "PageDown" => 0x22,
        "ArrowLeft" => 0x25,
        "ArrowUp" => 0x26,
        "ArrowRight" => 0x27,
        "ArrowDown" => 0x28,
        "ContextMenu" => 0x5D,
        "Space" => 0x20,
        "Tab" => 0x09,
        "Enter" | "NumpadEnter" => 0x0D,
        "Backspace" => 0x08,
        "Backquote" => 0xC0,
        "Minus" => 0xBD,
        "Equal" => 0xBB,
        "BracketLeft" => 0xDB,
        "BracketRight" => 0xDD,
        "Backslash" | "IntlBackslash" => 0xDC,
        "Semicolon" => 0xBA,
        "Quote" => 0xDE,
        "Comma" => 0xBC,
        "Period" => 0xBE,
        "Slash" => 0xBF,
        "NumpadMultiply" => 0x6A,
        "NumpadAdd" => 0x6B,
        "NumpadSubtract" => 0x6D,
        "NumpadDecimal" => 0x6E,
        "NumpadDivide" => 0x6F,
        "MediaPlayPause" => 0xB3,
        "MediaStop" => 0xB2,
        "MediaTrackNext" => 0xB0,
        "MediaTrackPrevious" => 0xB1,
        "AudioVolumeMute" => 0xAD,
        "LaunchApp1" => 0xB6,
        "LaunchApp2" => 0xB7,
        _ => {
            if let Some(c) = name.strip_prefix("Key") {
                let ch = c.chars().next().filter(|c| c.is_ascii_uppercase() && c.len_utf8() == 1)?;
                if c.len() != 1 {
                    return None;
                }
                return Some(ch as u32);
            }
            if let Some(d) = name.strip_prefix("Digit") {
                let n: u32 = d.parse().ok().filter(|n| *n <= 9)?;
                return Some(0x30 + n);
            }
            if let Some(d) = name.strip_prefix("Numpad") {
                let n: u32 = d.parse().ok().filter(|n| *n <= 9)?;
                return Some(0x60 + n);
            }
            let n: u32 = name.strip_prefix('F')?.parse().ok()?;
            if !(1..=24).contains(&n) {
                return None;
            }
            0x70 + n - 1
        }
    };
    Some(vk)
}

/// Made-up code for the Mac's Fn key, which Windows doesn't have.
const FN_KEY: u32 = 0x1_0000;

fn is_modifier(vk: u32) -> bool {
    matches!(vk, 0xA0..=0xA5 | 0x10 | 0x11 | 0x12 | 0x5B | 0x5C | FN_KEY)
}

static TARGET: AtomicU32 = AtomicU32::new(0);
static PAUSED: AtomicBool = AtomicBool::new(false);
static HELD: AtomicBool = AtomicBool::new(false);
static CHORDED: AtomicBool = AtomicBool::new(false);
/// A dictation is running.
static ACTIVE: AtomicBool = AtomicBool::new(false);

/// Tells the hook whether a dictation is running: then the hotkey keeps
/// working even if a game comes to the front, so it can always be stopped.
pub fn set_active(active: bool) {
    ACTIVE.store(active, Ordering::SeqCst);
}

/// Sets the key to watch; `None` turns single-key mode off.
pub fn set_target(name: Option<&str>) -> Result<(), String> {
    let vk = match name {
        Some(n) => vk_for(n).ok_or_else(|| format!("\"{n}\" can't be used on its own."))?,
        None => 0,
    };
    HELD.store(false, Ordering::SeqCst);
    TARGET.store(vk, Ordering::SeqCst);
    #[cfg(target_os = "macos")]
    {
        // The Mac tap needs Accessibility, so only start it once a key is chosen.
        if vk != 0 {
            mac::start();
        }
    }
    #[cfg(target_os = "linux")]
    linux::retarget();
    Ok(())
}

/// While the settings screen records a new hotkey, let every key through.
pub fn set_paused(paused: bool) {
    PAUSED.store(paused, Ordering::SeqCst);
    // Let go of a key CommaBird keeps from apps, so the picker sees it too.
    #[cfg(target_os = "linux")]
    linux::retarget();
}

/// What the hook saw, before deciding what it means.
#[derive(Clone, Copy, Debug)]
enum Raw {
    Down,
    Up,
    /// Another key went down while the hotkey was held (its key code).
    Other(u32),
}

static SINK: OnceLock<std::sync::mpsc::Sender<Raw>> = OnceLock::new();

/// Installs the hook on its own thread. `handler` runs on a worker thread so
/// the hook itself always returns instantly (Windows drops slow hooks).
/// `recording` says whether a dictation is running right now.
pub fn install<F: Fn(KeyEvent) + Send + 'static, R: Fn() -> bool + Send + 'static>(handler: F, recording: R) {
    let (tx, rx) = std::sync::mpsc::channel::<Raw>();
    if SINK.set(tx).is_err() {
        return;
    }
    std::thread::Builder::new()
        .name("commabird-key-events".into())
        .spawn(move || run_worker(rx, handler, recording))
        .ok();
    #[cfg(windows)]
    imp::spawn_hook_thread();
    #[cfg(target_os = "linux")]
    linux::start();
}

/// Turns raw key events into Pressed / Released / Chord / Cancel (the rules
/// live in keylogic.rs, where they're tested).
fn run_worker<F: Fn(KeyEvent), R: Fn() -> bool>(rx: std::sync::mpsc::Receiver<Raw>, handler: F, recording: R) {
    use crate::keylogic::{Input, KeyMachine};
    use std::sync::mpsc::RecvTimeoutError;
    let mut m = KeyMachine::default();
    loop {
        let wait = m.wait(std::time::Instant::now()).unwrap_or(std::time::Duration::from_secs(3600));
        let input = match rx.recv_timeout(wait) {
            Ok(Raw::Down) => {
                if HOOK_MISSED.swap(false, Ordering::Relaxed) {
                    crate::diag::log("hotkey seen by CommaBird's own window, not the keyboard hook");
                }
                Input::Down { recording: recording() }
            }
            Ok(Raw::Up) => Input::Up,
            Ok(Raw::Other(vk)) => {
                crate::diag::log(&format!(
                    "key 0x{vk:02X} went down while the hotkey was held{}",
                    if recording() { "" } else { ": a shortcut, so no dictation" }
                ));
                Input::Other
            }
            Err(RecvTimeoutError::Timeout) => Input::Timeout,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        // Read after the wait: the hotkey may have changed meanwhile (at
        // start-up it's set just after this thread starts), and a press read
        // as a plain key never gets its let-go.
        let modifier = is_modifier(TARGET.load(Ordering::Relaxed));
        for ev in m.feed(input, modifier, std::time::Instant::now()) {
            handler(ev);
        }
    }
}

fn send(ev: Raw) {
    if let Some(tx) = SINK.get() {
        let _ = tx.send(ev);
    }
}

/// Runs inside the hook: must be quick. Returns true when the key event
/// should be swallowed.
fn on_key(vk: u32, down: bool) -> bool {
    let target = TARGET.load(Ordering::Relaxed);
    // In a game with game mode on pause, or an app CommaBird ignores, the key
    // belongs to that app, unless it's needed to finish what it started (a
    // dictation, or a press under way).
    let game = (crate::games::paused() || crate::ignore::active()) && !ACTIVE.load(Ordering::Relaxed) && !HELD.load(Ordering::Relaxed);
    if target == 0 || PAUSED.load(Ordering::Relaxed) || game {
        return false;
    }
    if vk == target {
        if down {
            if !HELD.swap(true, Ordering::SeqCst) {
                CHORDED.store(false, Ordering::SeqCst);
                send(Raw::Down);
            }
        } else if HELD.swap(false, Ordering::SeqCst) {
            send(Raw::Up);
        }
        return !is_modifier(target);
    }
    if down && HELD.load(Ordering::Relaxed) && is_modifier(target) && !CHORDED.swap(true, Ordering::SeqCst) {
        send(Raw::Other(vk));
    }
    false
}

/// CommaBird's own window saw its hotkey go down or up. Windows doesn't always
/// show the keyboard hook keys typed into CommaBird's own window, so the window
/// reports them too. When the hook saw the same press, `HELD` makes the
/// second report a no-op.
pub fn from_window(code: &str, down: bool) {
    let Some(vk) = vk_for(code) else { return };
    if vk != 0 && vk == TARGET.load(Ordering::Relaxed) {
        let fresh = down && !HELD.load(Ordering::Relaxed);
        HOOK_MISSED.store(fresh, Ordering::Relaxed);
        on_key(vk, down);
        if fresh && !HELD.load(Ordering::Relaxed) {
            HOOK_MISSED.store(false, Ordering::Relaxed);
        }
    }
}

/// The last press reached CommaBird only through its own window.
static HOOK_MISSED: AtomicBool = AtomicBool::new(false);

/// Alt opens menu bars and Win opens Start when released on their own.
#[cfg_attr(not(windows), allow(dead_code))]
fn needs_menu_mask(vk: u32) -> bool {
    matches!(vk, 0xA4 | 0xA5 | 0x5B | 0x5C)
}

#[cfg(windows)]
mod imp {
    use super::*;
    use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    use windows::Win32::UI::WindowsAndMessaging::*;

    pub fn spawn_hook_thread() {
        std::thread::Builder::new()
            .name("commabird-key-hook".into())
            .spawn(|| unsafe {
                // Windows skips a keyboard hook that answers late, so this
                // thread must never wait behind busy ones (the offline engine).
                use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL};
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
                let hook = match SetWindowsHookExW(WH_KEYBOARD_LL, Some(proc_), None, 0) {
                    Ok(h) => h,
                    Err(e) => {
                        log::warn!("keyboard hook failed: {e}");
                        return;
                    }
                };
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                let _ = UnhookWindowsHookEx(hook);
            })
            .ok();
    }

    unsafe extern "system" fn proc_(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 {
            let info = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
            // Ignore keys we (or other tools) inject, such as our own Ctrl+V.
            if info.flags.0 & LLKHF_INJECTED.0 == 0 {
                let msg = wparam.0 as u32;
                let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
                let up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
                if down || up {
                    let vk = info.vkCode;
                    let was_held = HELD.load(Ordering::Relaxed);
                    let swallow = on_key(vk, down);
                    if up && was_held && vk == TARGET.load(Ordering::Relaxed) && needs_menu_mask(vk) && !CHORDED.load(Ordering::Relaxed) {
                        mask_menu();
                    }
                    if swallow {
                        return LRESULT(1);
                    }
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }

    /// Sends an unassigned key (0xE8) so a lone Alt release doesn't open menus.
    unsafe fn mask_menu() {
        let key = |up: bool| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0xE8),
                    wScan: 0,
                    dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                    time: 0,
                    dwExtraInfo: crate::destination::MENU_MASK,
                },
            },
        };
        SendInput(&[key(false), key(true)], std::mem::size_of::<INPUT>() as i32);
    }
}

/// macOS: a CGEventTap does what the Windows keyboard hook does. Modifier
/// keys arrive as "flags changed" events, so up/down comes from the flags.
#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use std::ffi::c_void;
    use std::sync::atomic::AtomicPtr;

    type Callback = extern "C" fn(*mut c_void, u32, *mut c_void, *mut c_void) -> *mut c_void;

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn CGEventTapCreate(tap: u32, place: u32, options: u32, mask: u64, cb: Callback, info: *mut c_void) -> *mut c_void;
        fn CGEventTapEnable(tap: *mut c_void, enable: bool);
        fn CGEventGetIntegerValueField(ev: *mut c_void, field: u32) -> i64;
        fn CGEventGetFlags(ev: *mut c_void) -> u64;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        static kCFRunLoopCommonModes: *const c_void;
        fn CFMachPortCreateRunLoopSource(alloc: *const c_void, port: *mut c_void, order: isize) -> *mut c_void;
        fn CFRunLoopGetCurrent() -> *mut c_void;
        fn CFRunLoopAddSource(rl: *mut c_void, source: *mut c_void, mode: *const c_void);
        fn CFRunLoopRun();
    }

    const SESSION_TAP: u32 = 1;
    const HEAD_INSERT: u32 = 0;
    const KEY_DOWN: u32 = 10;
    const KEY_UP: u32 = 11;
    const FLAGS_CHANGED: u32 = 12;
    const DISABLED_BY_TIMEOUT: u32 = 0xFFFF_FFFE;
    const DISABLED_BY_USER: u32 = 0xFFFF_FFFF;
    const FIELD_KEYCODE: u32 = 9;
    /// kCGEventSourceUnixProcessID: which process posted the event.
    const FIELD_SOURCE_PID: u32 = 41;
    const CAPS_LOCK: u32 = 0x14;
    /// Stands in for keys with no Windows equivalent, so they still count
    /// as "another key" while a modifier hotkey is held.
    const UNKNOWN: u32 = 0xFFFF_FFFE;

    static STARTED: AtomicBool = AtomicBool::new(false);
    static TAP: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());

    pub fn start() {
        if STARTED.swap(true, Ordering::SeqCst) {
            return;
        }
        std::thread::Builder::new()
            .name("commabird-key-tap".into())
            .spawn(|| unsafe {
                let mask = (1u64 << KEY_DOWN) | (1 << KEY_UP) | (1 << FLAGS_CHANGED);
                // Fails until CommaBird is allowed under Accessibility; keep trying.
                let tap = loop {
                    let tap = CGEventTapCreate(SESSION_TAP, HEAD_INSERT, 0, mask, callback, std::ptr::null_mut());
                    if !tap.is_null() {
                        break tap;
                    }
                    std::thread::sleep(std::time::Duration::from_secs(2));
                };
                TAP.store(tap, Ordering::SeqCst);
                let source = CFMachPortCreateRunLoopSource(std::ptr::null(), tap, 0);
                CFRunLoopAddSource(CFRunLoopGetCurrent(), source, kCFRunLoopCommonModes);
                CGEventTapEnable(tap, true);
                CFRunLoopRun();
            })
            .ok();
    }

    extern "C" fn callback(_proxy: *mut c_void, ty: u32, ev: *mut c_void, _info: *mut c_void) -> *mut c_void {
        unsafe {
            if ty == DISABLED_BY_TIMEOUT || ty == DISABLED_BY_USER {
                let tap = TAP.load(Ordering::SeqCst);
                if !tap.is_null() {
                    CGEventTapEnable(tap, true);
                }
                return ev;
            }
            // Ignore keys CommaBird itself posts (Cmd+V, Delete), like the Windows
            // hook ignores injected keys; otherwise live typing's paste while
            // the hotkey is held would look like a shortcut and end the
            // recording.
            if CGEventGetIntegerValueField(ev, FIELD_SOURCE_PID) == std::process::id() as i64 {
                return ev;
            }
            let code = CGEventGetIntegerValueField(ev, FIELD_KEYCODE) as u16;
            let vk = vk_from_mac(code).unwrap_or(UNKNOWN);
            let swallow = match ty {
                KEY_DOWN => on_key(vk, true),
                KEY_UP => on_key(vk, false),
                FLAGS_CHANGED => {
                    if vk == CAPS_LOCK {
                        // The lock toggles in hardware: treat each change as a tap.
                        on_key(vk, true);
                        on_key(vk, false);
                    } else if let Some(bit) = flag_bit(vk) {
                        on_key(vk, CGEventGetFlags(ev) & bit != 0);
                    }
                    false
                }
                _ => false,
            };
            if swallow {
                std::ptr::null_mut()
            } else {
                ev
            }
        }
    }

    /// Device-dependent flag bit for each side's modifier.
    fn flag_bit(vk: u32) -> Option<u64> {
        Some(match vk {
            0xA2 => 0x0000_0001, // left control
            0xA0 => 0x0000_0002, // left shift
            0xA1 => 0x0000_0004, // right shift
            0x5B => 0x0000_0008, // left command
            0x5C => 0x0000_0010, // right command
            0xA4 => 0x0000_0020, // left option
            0xA5 => 0x0000_0040, // right option
            0xA3 => 0x0000_2000, // right control
            FN_KEY => 0x0080_0000,
            _ => return None,
        })
    }

    /// Mac virtual key codes (kVK_*) to the Windows codes used everywhere else.
    fn vk_from_mac(code: u16) -> Option<u32> {
        const LETTERS: [(u16, u8); 26] = [
            (0x00, b'A'), (0x0B, b'B'), (0x08, b'C'), (0x02, b'D'), (0x0E, b'E'), (0x03, b'F'),
            (0x05, b'G'), (0x04, b'H'), (0x22, b'I'), (0x26, b'J'), (0x28, b'K'), (0x25, b'L'),
            (0x2E, b'M'), (0x2D, b'N'), (0x1F, b'O'), (0x23, b'P'), (0x0C, b'Q'), (0x0F, b'R'),
            (0x01, b'S'), (0x11, b'T'), (0x20, b'U'), (0x09, b'V'), (0x0D, b'W'), (0x07, b'X'),
            (0x10, b'Y'), (0x06, b'Z'),
        ];
        if let Some((_, c)) = LETTERS.iter().find(|(k, _)| *k == code) {
            return Some(*c as u32);
        }
        const DIGITS: [u16; 10] = [0x1D, 0x12, 0x13, 0x14, 0x15, 0x17, 0x16, 0x1A, 0x1C, 0x19];
        if let Some(n) = DIGITS.iter().position(|k| *k == code) {
            return Some(0x30 + n as u32);
        }
        const KEYPAD: [u16; 10] = [0x52, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5B, 0x5C];
        if let Some(n) = KEYPAD.iter().position(|k| *k == code) {
            return Some(0x60 + n as u32);
        }
        const FKEYS: [u16; 20] = [
            0x7A, 0x78, 0x63, 0x76, 0x60, 0x61, 0x62, 0x64, 0x65, 0x6D, 0x67, 0x6F, 0x69, 0x6B, 0x71,
            0x6A, 0x40, 0x4F, 0x50, 0x5A,
        ];
        if let Some(n) = FKEYS.iter().position(|k| *k == code) {
            return Some(0x70 + n as u32);
        }
        Some(match code {
            0x3B => 0xA2,
            0x3E => 0xA3,
            0x3A => 0xA4,
            0x3D => 0xA5,
            0x38 => 0xA0,
            0x3C => 0xA1,
            0x37 => 0x5B,
            0x36 => 0x5C,
            0x3F => FN_KEY,
            0x39 => CAPS_LOCK,
            0x31 => 0x20,
            0x30 => 0x09,
            0x24 | 0x4C => 0x0D,
            0x33 => 0x08,
            0x75 => 0x2E,
            0x73 => 0x24,
            0x77 => 0x23,
            0x74 => 0x21,
            0x79 => 0x22,
            0x7B => 0x25,
            0x7E => 0x26,
            0x7C => 0x27,
            0x7D => 0x28,
            0x72 => 0x2D,
            0x32 => 0xC0,
            0x1B => 0xBD,
            0x18 => 0xBB,
            0x21 => 0xDB,
            0x1E => 0xDD,
            0x2A | 0x0A => 0xDC,
            0x29 => 0xBA,
            0x27 => 0xDE,
            0x2B => 0xBC,
            0x2F => 0xBE,
            0x2C => 0xBF,
            0x43 => 0x6A,
            0x45 => 0x6B,
            0x4E => 0x6D,
            0x41 => 0x6E,
            0x4B => 0x6F,
            0x4A => 0xAD,
            _ => return None,
        })
    }
}

/// Linux (X11): XInput 2 raw key events from the root window show every key
/// going down or up in any app, modifiers included, like the Windows hook.
/// They can't stop a key reaching the app, so a hotkey that isn't a modifier
/// (Caps Lock, F-keys) is also grabbed: X then hands its press to CommaBird, and
/// CommaBird lets go of the keyboard at once so everything after it flows as
/// usual. Keys pressed by software (XTEST) count too, since keyboard sharing
/// and remote desktops type that way; only the ones CommaBird pressed itself (its
/// Ctrl+V) are skipped.
#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use x11rb::connection::Connection;
    use x11rb::protocol::xinput::{self, ConnectionExt as _};
    use x11rb::protocol::xkb::{self, ConnectionExt as _};
    use x11rb::protocol::xproto::{self, ConnectionExt as _, CreateWindowAux, EventMask, GrabMode, ModMask, WindowClass};
    use x11rb::protocol::Event;
    use x11rb::rust_connection::RustConnection;

    static STARTED: AtomicBool = AtomicBool::new(false);
    /// CommaBird's hidden window on the watcher's connection, to wake it.
    static WAKE: AtomicU32 = AtomicU32::new(0);
    /// Stands in for keys with no Windows equivalent.
    const UNKNOWN: u32 = 0xFFFF_FFFE;
    const CAPS_LOCK: u32 = 0x14;
    /// XIAllDevices and XIAllMasterDevices.
    const ALL_DEVICES: u16 = 0;
    const ALL_MASTERS: u16 = 1;

    pub fn start() {
        if !crate::x11::available() {
            crate::diag::log("no X server (Wayland?): single-key hotkeys are off");
            return;
        }
        if STARTED.swap(true, Ordering::SeqCst) {
            return;
        }
        std::thread::Builder::new()
            .name("commabird-key-watch".into())
            .spawn(|| {
                if let Err(e) = watch() {
                    crate::diag::log(&format!("keyboard watcher stopped: {e}"));
                }
                STARTED.store(false, Ordering::SeqCst);
            })
            .ok();
    }

    /// Tells the watcher the hotkey changed, so it grabs the right key.
    pub fn retarget() {
        let wake = WAKE.load(Ordering::SeqCst);
        if wake == 0 {
            return;
        }
        let Some((conn, _)) = crate::x11::connect() else { return };
        let ev = xproto::ClientMessageEvent::new(32, wake, xproto::AtomEnum::INTEGER, [0u32; 5]);
        let _ = conn.send_event(false, wake, EventMask::NO_EVENT, ev);
        let _ = conn.flush();
    }

    fn watch() -> Result<(), String> {
        let (conn, screen) = crate::x11::connect().ok_or("can't reach the X server")?;
        let root = conn.setup().roots[screen].root;
        let v = conn.xinput_xi_query_version(2, 2).map_err(|e| e.to_string())?.reply().map_err(|e| format!("no XInput 2: {e}"))?;
        let xkb = conn.xkb_use_extension(1, 0).ok().and_then(|c| c.reply().ok()).is_some_and(|r| r.supported);
        let wake = conn.generate_id().map_err(|e| e.to_string())?;
        conn.create_window(0, wake, root, 0, 0, 1, 1, 0, WindowClass::INPUT_ONLY, 0, &CreateWindowAux::new()).map_err(|e| e.to_string())?;
        conn.xinput_xi_select_events(
            root,
            &[
                xinput::EventMask { deviceid: ALL_MASTERS, mask: vec![xinput::XIEventMask::RAW_KEY_PRESS | xinput::XIEventMask::RAW_KEY_RELEASE] },
                xinput::EventMask { deviceid: ALL_DEVICES, mask: vec![xinput::XIEventMask::HIERARCHY] },
            ],
        )
        .map_err(|e| e.to_string())?
        .check()
        .map_err(|e| format!("can't watch the keyboard: {e}"))?;
        WAKE.store(wake, Ordering::SeqCst);
        crate::diag::log(&format!("keyboard watcher on (XInput {}.{})", v.major_version, v.minor_version));
        let mut xtest = xtest_devices(&conn);
        let mut told_software = false;
        let mut grabbed = None;
        regrab(&conn, root, &mut grabbed);
        loop {
            let ev = conn.wait_for_event().map_err(|e| e.to_string())?;
            let down = matches!(ev, Event::XinputRawKeyPress(_));
            match ev {
                Event::XinputRawKeyPress(e) | Event::XinputRawKeyRelease(e) => {
                    let software = xtest.contains(&e.sourceid);
                    if software && crate::x11::pressed_by_commabird(e.detail) {
                        continue;
                    }
                    let vk = (e.detail as u32).checked_sub(8).and_then(vk_from_evdev).unwrap_or(UNKNOWN);
                    let target = TARGET.load(Ordering::Relaxed);
                    if down && vk != target && e.flags.contains(xinput::KeyEventFlags::KEY_REPEAT) {
                        continue;
                    }
                    if software && down && vk == target && !told_software {
                        told_software = true;
                        crate::diag::log("hotkey came from a software keyboard (keyboard sharing or a remote desktop)");
                    }
                    let was_held = HELD.load(Ordering::Relaxed);
                    on_key(vk, down);
                    if down && vk == target && !was_held && HELD.load(Ordering::Relaxed) && is_alt(vk) {
                        mask_menu(&conn, root);
                    }
                    if xkb && vk == CAPS_LOCK && target == CAPS_LOCK && !PAUSED.load(Ordering::Relaxed) {
                        // Keep capitals off: the key is CommaBird's now.
                        let lock = ModMask::LOCK;
                        let _ = conn.xkb_latch_lock_state(xkb::ID::USE_CORE_KBD.into(), lock, ModMask::from(0u16), false, xkb::Group::M1, ModMask::from(0u16), false, 0);
                        let _ = conn.flush();
                    }
                }
                // The grabbed hotkey's press: let go of the keyboard at once.
                Event::KeyPress(e) => {
                    let _ = conn.ungrab_keyboard(e.time);
                    let _ = conn.flush();
                }
                Event::ClientMessage(m) if m.window == wake => regrab(&conn, root, &mut grabbed),
                Event::XinputHierarchy(_) => xtest = xtest_devices(&conn),
                _ => {}
            }
        }
    }

    /// The keyboards that only carry keys pressed by software.
    fn xtest_devices(conn: &RustConnection) -> Vec<u16> {
        let Ok(Ok(r)) = conn.xinput_xi_query_device(ALL_DEVICES).map(|c| c.reply()) else { return Vec::new() };
        r.infos.iter().filter(|d| String::from_utf8_lossy(&d.name).contains("XTEST")).map(|d| d.deviceid).collect()
    }

    fn is_alt(vk: u32) -> bool {
        matches!(vk, 0xA4 | 0xA5)
    }

    /// Alt let go of on its own opens the menu bar in Firefox, Thunderbird
    /// and LibreOffice, which would then take the dictation's Ctrl+V. As on
    /// Windows, a key with nothing on it is pressed while Alt is still down,
    /// so the apps see Alt used for a shortcut instead. Sent when Alt goes
    /// down: by the time X says it went up, the apps have seen that too.
    fn mask_menu(conn: &RustConnection, root: u32) {
        use x11rb::protocol::xtest::ConnectionExt as _;
        let Some(code) = blank_key(conn) else { return };
        crate::x11::note_pressed(code);
        let _ = conn.xtest_fake_input(2, code, 0, root, 0, 0, 0);
        let _ = conn.xtest_fake_input(3, code, 0, root, 0, 0, 0);
        let _ = conn.flush();
    }

    /// The lowest key with nothing on it in the keyboard map. Typing borrows
    /// the highest one (x11::type_text), so they never meet.
    fn blank_key(conn: &RustConnection) -> Option<u8> {
        let setup = conn.setup();
        let (min, max) = (setup.min_keycode, setup.max_keycode);
        let r = conn.get_keyboard_mapping(min, max - min + 1).ok()?.reply().ok()?;
        let per = usize::from(r.keysyms_per_keycode).max(1);
        let blank: Vec<u8> = r.keysyms.chunks(per).enumerate().filter(|(_, row)| row.iter().all(|s| *s == 0)).map(|(i, _)| min + i as u8).collect();
        // Skip the lowest code (8), which no keyboard has, and keep the highest for typing.
        let usable = blank.iter().copied().filter(|c| *c > 8).collect::<Vec<_>>();
        (usable.len() >= 2).then(|| usable[0])
    }

    /// The hotkey alone and with Shift (command mode), each also with Caps
    /// Lock and Num Lock on. Not "any modifier": the window manager already
    /// has Alt+F4 and friends, and X refuses a grab that overlaps another.
    fn grab_mods() -> Vec<ModMask> {
        let locks = [0u16, ModMask::LOCK.into(), ModMask::M2.into(), u16::from(ModMask::LOCK) | u16::from(ModMask::M2)];
        [0u16, ModMask::SHIFT.into()].iter().flat_map(|m| locks.iter().map(move |l| ModMask::from(m | l))).collect()
    }

    /// Grabs the hotkey when it isn't a modifier, so apps don't see it.
    fn regrab(conn: &RustConnection, root: u32, grabbed: &mut Option<u8>) {
        if let Some(code) = grabbed.take() {
            for m in grab_mods() {
                let _ = conn.ungrab_key(code, root, m);
            }
        }
        let target = TARGET.load(Ordering::Relaxed);
        if target != 0 && !is_modifier(target) && !PAUSED.load(Ordering::Relaxed) {
            if let Some(code) = evdev_from_vk(target).and_then(|c| u8::try_from(c + 8).ok()) {
                let ok = grab_mods()
                    .into_iter()
                    .map(|m| conn.grab_key(false, root, m, code, GrabMode::ASYNC, GrabMode::ASYNC).map(|c| c.check().is_ok()).unwrap_or(false))
                    .collect::<Vec<_>>();
                *grabbed = Some(code);
                if !ok[0] {
                    crate::diag::log("hotkey: another app has this key too, so it still reaches apps");
                }
            }
        }
        let _ = conn.flush();
    }

    /// Linux key codes (evdev, X keycode - 8) and the Windows codes used
    /// everywhere else. They name physical keys, whatever the layout.
    const EVDEV: [(u32, u32); 99] = [
        (1, 0x1B), (2, 0x31), (3, 0x32), (4, 0x33), (5, 0x34), (6, 0x35), (7, 0x36), (8, 0x37), (9, 0x38), (10, 0x39),
        (11, 0x30), (12, 0xBD), (13, 0xBB), (14, 0x08), (15, 0x09), (16, 0x51), (17, 0x57), (18, 0x45), (19, 0x52),
        (20, 0x54), (21, 0x59), (22, 0x55), (23, 0x49), (24, 0x4F), (25, 0x50), (26, 0xDB), (27, 0xDD), (28, 0x0D),
        (29, 0xA2), (30, 0x41), (31, 0x53), (32, 0x44), (33, 0x46), (34, 0x47), (35, 0x48), (36, 0x4A), (37, 0x4B),
        (38, 0x4C), (39, 0xBA), (40, 0xDE), (41, 0xC0), (42, 0xA0), (43, 0xDC), (44, 0x5A), (45, 0x58), (46, 0x43),
        (47, 0x56), (48, 0x42), (49, 0x4E), (50, 0x4D), (51, 0xBC), (52, 0xBE), (53, 0xBF), (54, 0xA1), (55, 0x6A),
        (56, 0xA4), (57, 0x20), (58, 0x14), (59, 0x70), (60, 0x71), (61, 0x72), (62, 0x73), (63, 0x74), (64, 0x75),
        (65, 0x76), (66, 0x77), (67, 0x78), (68, 0x79), (69, 0x90), (70, 0x91), (71, 0x67), (72, 0x68), (73, 0x69),
        (74, 0x6D), (75, 0x64), (76, 0x65), (77, 0x66), (78, 0x6B), (79, 0x61), (80, 0x62), (81, 0x63), (82, 0x60),
        (83, 0x6E), (86, 0xDC), (87, 0x7A), (88, 0x7B), (96, 0x0D), (97, 0xA3), (98, 0x6F), (99, 0x2C), (100, 0xA5),
        (102, 0x24), (103, 0x26), (104, 0x21), (105, 0x25), (106, 0x27), (107, 0x23), (108, 0x28), (109, 0x22),
    ];
    const EVDEV_MORE: [(u32, u32); 13] = [
        (110, 0x2D), (111, 0x2E), (113, 0xAD), (119, 0x13), (125, 0x5B), (126, 0x5C), (127, 0x5D), (163, 0xB0),
        (164, 0xB3), (165, 0xB1), (166, 0xB2), (148, 0xB6), (149, 0xB7),
    ];

    pub(super) fn vk_from_evdev(code: u32) -> Option<u32> {
        // F13-F24.
        if (183..=194).contains(&code) {
            return Some(0x7C + code - 183);
        }
        EVDEV.iter().chain(EVDEV_MORE.iter()).find(|(c, _)| *c == code).map(|(_, vk)| *vk)
    }

    pub(super) fn evdev_from_vk(vk: u32) -> Option<u32> {
        // Enter: the main key, not the keypad's.
        if vk == 0x0D {
            return Some(28);
        }
        (183..=194).find(|c| vk_from_evdev(*c) == Some(vk)).or_else(|| (0..256).find(|c| vk_from_evdev(*c) == Some(vk)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_map_to_keys() {
        assert_eq!(vk_for("RightCtrl"), Some(0xA3));
        assert_eq!(vk_for("F9"), Some(0x78));
        assert_eq!(vk_for("F25"), None);
        assert_eq!(vk_for("KeyA"), Some(0x41));
        assert_eq!(vk_for("Digit7"), Some(0x37));
        assert_eq!(vk_for("Escape"), None);
        assert_eq!(vk_for("LeftAlt"), Some(0xA4));
        assert_eq!(vk_for("Dictation"), None, "a source build never remaps the system microphone key");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_keys_round_trip() {
        use linux::{evdev_from_vk, vk_from_evdev};
        assert_eq!(vk_from_evdev(97), vk_for("RightCtrl"));
        assert_eq!(vk_from_evdev(126), vk_for("RightWin"));
        assert_eq!(vk_from_evdev(58), vk_for("CapsLock"));
        assert_eq!(vk_from_evdev(67), vk_for("F9"));
        assert_eq!(vk_from_evdev(194), vk_for("F24"));
        for name in ["RightCtrl", "RightAlt", "CapsLock", "F1", "F12", "F13", "F24", "KeyA", "Digit0", "Enter", "Pause", "ScrollLock", "Insert", "Backquote", "Numpad5", "ContextMenu"] {
            let vk = vk_for(name).unwrap();
            let code = evdev_from_vk(vk).unwrap_or_else(|| panic!("{name} has no Linux key"));
            assert_eq!(vk_from_evdev(code), Some(vk), "{name}");
        }
    }
}
