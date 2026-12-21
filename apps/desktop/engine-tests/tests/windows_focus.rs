//! Exercise the real Windows focus checks across processes. A private
//! browser page switches between two inputs inside the same native control.
#![cfg(windows)]

use commabird_engine_tests::context;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowTextW};

mod diag {
    pub fn log(message: &str) { eprintln!("{message}"); }
}

#[allow(dead_code)]
#[path = "../../src-tauri/src/destination.rs"]
mod destination;

fn wait_for_title(expected: &str) -> HWND {
    let start = Instant::now();
    loop {
        let window = unsafe { GetForegroundWindow() };
        let mut buf = [0u16; 128];
        let n = unsafe { GetWindowTextW(window, &mut buf) };
        if String::from_utf16_lossy(&buf[..n as usize]).contains(expected) {
            return window;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "test page didn't report {expected}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
#[ignore = "launches Chrome on a disposable Windows desktop"]
fn browser_fields() {
    assert_eq!(std::env::var("COMMABIRD_DISPOSABLE_WINDOWS_DESKTOP").as_deref(), Ok("1"));
    for field in ["<input>", "<textarea></textarea>", "<div contenteditable role=textbox></div>"] {
        eprintln!("Checking {field}");
        check_browser(field);
    }
}

fn check_browser(field: &str) {
    let chrome = std::env::var_os("COMMABIRD_TEST_CHROME").map(PathBuf::from)
        .expect("Set COMMABIRD_TEST_CHROME to the isolated Chrome for Testing executable");
    let root = std::env::temp_dir().join(format!("commabird-focus-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let page = root.join("test.html");
    std::fs::write(&page, format!(r#"<!doctype html>
        {field}{field}
        <script>
        const [first, second] = document.querySelectorAll('input,textarea,div');
        first.id = 'first';
        second.id = 'second';
        document.addEventListener('focusin', e => document.title = 'CommaBird-focus-' + e.target.id);
        first.focus();
        </script>"#)).unwrap();
    let mut browser = Command::new(chrome)
        .args(["--no-first-run", "--no-default-browser-check", "--disable-background-networking"])
        .arg(format!("--user-data-dir={}", root.join("profile").display()))
        .arg(format!("--app=file:///{}", page.to_string_lossy().replace('\\', "/")))
        .spawn().unwrap();
    let window = wait_for_title("CommaBird-focus-first");
    let target = destination::Destination::capture();
    let _ = context::nearby();
    std::thread::sleep(Duration::from_millis(500));
    let early = target.current();
    std::thread::sleep(Duration::from_secs(2));
    let final_paste = target.current();
    let identified = target.has_field();
    // Both elements share a native control. Moving before UIA's first
    // answer must not turn the second element into the original target.
    let mut second = HWND::default();
    let pending = destination::Destination::capture_during(|| {
        use windows::Win32::UI::Input::KeyboardAndMouse::*;
        let tab = |flags| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VK_TAB, dwFlags: flags, ..Default::default() } },
        };
        let keys = [tab(KEYBD_EVENT_FLAGS(0)), tab(KEYEVENTF_KEYUP)];
        assert_eq!(unsafe { SendInput(&keys, std::mem::size_of::<INPUT>() as i32) }, 2);
        second = wait_for_title("CommaBird-focus-second");
    });
    let interrupted = !pending.current();
    let moved = !target.current();
    let _ = browser.kill();
    let _ = browser.wait();
    let _ = std::fs::remove_dir_all(root);
    eprintln!("Browser field identified={identified}, early={early}, final={final_paste}, move detected={moved}, move during lookup detected={interrupted}");
    assert_eq!(window, second);
    assert!(identified && early && final_paste && moved && interrupted);
}
