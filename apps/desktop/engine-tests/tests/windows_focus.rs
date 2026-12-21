//! Exercise the real Windows focus checks across processes. A private
//! browser page switches between fields inside the same native control.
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
    struct Browser(std::process::Child, PathBuf);
    impl Drop for Browser {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
            let _ = std::fs::remove_dir_all(&self.1);
        }
    }
    let chrome = std::env::var_os("COMMABIRD_TEST_CHROME").map(PathBuf::from)
        .expect("Set COMMABIRD_TEST_CHROME to the isolated Chrome for Testing executable");
    let root = std::env::temp_dir().join(format!("commabird-focus-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let page = root.join("test.html");
    std::fs::write(&page, format!(r#"<!doctype html>
        <input id="start">{field}{field}
        <script>
        const [start, first, second] = document.querySelectorAll('input,textarea,div');
        start.id = 'start';
        first.id = 'first';
        second.id = 'second';
        first.tabIndex = second.tabIndex = 0;
        // The parser can focus an element before the new desktop window
        // receives keys. Signal readiness only after it owns keyboard focus.
        function ready() {{
          if (document.readyState !== 'complete' || !document.hasFocus()) {{
            return requestAnimationFrame(ready);
          }}
          start.focus();
          requestAnimationFrame(() => {{
            if (!document.hasFocus() || document.activeElement !== start) return ready();
            document.addEventListener('focusin', e => document.title = 'CommaBird-focus-' + e.target.id);
            document.title = 'CommaBird-focus-start';
          }});
        }}
        requestAnimationFrame(ready);
        </script>"#)).unwrap();
    let browser = Command::new(chrome)
        .args(["--no-first-run", "--no-default-browser-check", "--disable-background-networking"])
        .arg(format!("--user-data-dir={}", root.join("profile").display()))
        .arg(format!("--app=file:///{}", page.to_string_lossy().replace('\\', "/")))
        .spawn().unwrap();
    let _browser = Browser(browser, root);
    // First exercise an actual field switch while the browser's accessibility
    // tree starts. A fresh dictation after the switch must identify the editor.
    let window = wait_for_title("CommaBird-focus-start");
    destination::Destination::assert_tab_cancels(|| {
        assert_eq!(window, wait_for_title("CommaBird-focus-first"));
    });
    let target = destination::Destination::capture();
    assert!(target.nearby().is_some(), "screen context could not confirm the stable editor");
    std::thread::sleep(Duration::from_millis(500));
    let early = target.current();
    std::thread::sleep(Duration::from_secs(2));
    let final_paste = target.current();
    let identified = target.has_field();
    // Repeat with the accessibility tree active, then verify that even
    // the previously confirmed target cannot authorize another field.
    destination::Destination::assert_tab_cancels(|| {
        assert_eq!(window, wait_for_title("CommaBird-focus-second"));
    });
    let moved = !target.current();
    let late = target.without_initial_field().current();
    assert!(target.nearby().is_none(), "screen context followed the wrong field");
    eprintln!("Browser field identified={identified}, early={early}, final={final_paste}, move detected={moved}");
    assert!(!late, "a late accessibility answer cannot authorize the second field");
    assert!(identified && early && final_paste && moved);
}
