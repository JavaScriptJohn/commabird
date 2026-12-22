//! Real UI Automation, SendInput and clipboard rendering on a disposable
//! Windows desktop. Never run automatically on a developer's computer.

use super::{delivery, Session};
use crate::{config::Prefs, destination::Destination, paste};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Controls::EM_SETSEL;
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::*;

fn wait_for(what: &str, mut condition: impl FnMut() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(start.elapsed() < Duration::from_secs(20), "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(15));
    }
}

fn text(field: HWND) -> String {
    let mut buf = [0u16; 256];
    let len = unsafe { GetWindowTextW(field, &mut buf) };
    String::from_utf16_lossy(&buf[..len as usize])
}

// The UI thread must pump messages while the dictation thread queries it.
fn editor() -> (HWND, HWND, HWND) {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || unsafe {
        let app = CreateWindowExW(
            WINDOW_EX_STYLE::default(), w!("STATIC"), w!("CommaBird delivery test"), WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            20, 20, 640, 240, None, None, None, None,
        ).unwrap();
        let field = |y| CreateWindowExW(
            WINDOW_EX_STYLE::default(), w!("EDIT"), w!(""),
            WS_CHILD | WS_BORDER | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            5, y, 560, 60, Some(app), None, None, None,
        ).unwrap();
        let a = field(10);
        let b = field(90);
        let _ = SetForegroundWindow(app);
        let _ = SetFocus(Some(a));
        tx.send([app, a, b].map(|h| h.0 as usize)).unwrap();
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            if msg.message == WM_APP {
                let _ = SetFocus(Some(if msg.wParam.0 == 0 { b } else { a }));
            } else if msg.message == WM_CLOSE {
                let _ = DestroyWindow(app);
                break;
            } else {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    });
    let [app, a, b] = rx.recv_timeout(Duration::from_secs(10)).unwrap().map(|h| HWND(h as *mut _));
    wait_for("the test window", || unsafe { GetForegroundWindow() == app });
    (app, a, b)
}

fn session() -> Session {
    session_at(Destination::capture())
}

fn focused(app: HWND, control: HWND) -> bool {
    let mut info = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    unsafe { GetForegroundWindow() == app && GetGUIThreadInfo(0, &mut info).is_ok() && info.hwndFocus == control }
}

fn first_paste(s: &Session, app: HWND, control: HWND, value: &str) {
    let start = Instant::now();
    if delivery::insert(s, "", value, None).is_err() {
        panic!("First paste stopped after {:?}, same control={}, field identified={}, decision={:?}",
            start.elapsed(), focused(app, control), s.target.has_field(), crate::diagnostics::last_test_decision());
    }
}

fn session_at(target: Destination) -> Session {
    Session {
        id: 1, cfg: Default::default(), prefs: Prefs { restore_clipboard: true, trailing_space: false, ..Default::default() },
        command: false, game_chat: false, target, receipt: Default::default(), chunks: Default::default(),
    }
}

// The 0.20.3 guard treated a change to the idle timer as a change of field.
// Make sure the event actually advanced that timer inside the lookup.
fn during_input(release: bool) -> Session {
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    let key = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VK_RCONTROL, dwFlags: flags, ..Default::default() } },
    };
    let send = |event| unsafe { assert_eq!(SendInput(&[event], std::mem::size_of::<INPUT>() as i32), 1) };
    let last_input = || {
        let mut info = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, ..Default::default() };
        assert!(unsafe { GetLastInputInfo(&mut info) }.as_bool());
        info.dwTime
    };
    if release {
        send(key(KEYEVENTF_EXTENDEDKEY));
        wait_for("Right Ctrl to go down", || unsafe { GetAsyncKeyState(VK_RCONTROL.0 as i32) < 0 });
    }
    let target = Destination::capture_during(|| {
        let before = last_input();
        std::thread::sleep(Duration::from_millis(65));
        if release {
            send(key(KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP));
        } else {
            send(INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 { mi: MOUSEINPUT { dx: 4, dy: 1, dwFlags: MOUSEEVENTF_MOVE, ..Default::default() } },
            });
        }
        wait_for("input during the initial focus lookup", || last_input() != before);
    });
    session_at(target)
}

#[test]
#[ignore = "sends a real paste in an isolated Electron profile on disposable Windows runners"]
fn electron_composer() {
    assert_eq!(std::env::var("COMMABIRD_DISPOSABLE_WINDOWS_DESKTOP").as_deref(), Ok("1"));
    // Close the isolated app even when an assertion fails. Otherwise its
    // locked executable can hide the real failure during runner cleanup.
    struct Composer(std::process::Child, std::path::PathBuf);
    impl Drop for Composer {
        fn drop(&mut self) {
            if let Ok(None) = self.0.try_wait() {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
            let _ = std::fs::remove_dir_all(&self.1);
        }
    }
    let electron = std::env::var_os("COMMABIRD_TEST_ELECTRON").unwrap();
    let profile = std::env::temp_dir().join(format!("commabird-chat-{}", std::process::id()));
    let child = std::process::Command::new(electron)
        .arg(format!("--user-data-dir={}", profile.display()))
        .arg("build-support/electron-test.cjs")
        .spawn().unwrap();
    let mut composer = Composer(child, profile);
    let active = || unsafe { GetForegroundWindow() };
    wait_for("the search box", || text(active()) == "CommaBird search");
    let app = active();
    Destination::assert_tab_cancels(|| {
        wait_for("the empty composer", || text(active()) == "CommaBird composer | (empty)");
    });
    let s = during_input(true);
    assert!(s.target.nearby().is_some(), "the composer's focus was not confirmed");
    std::thread::sleep(Duration::from_secs(2));
    assert!(s.target.has_field(), "the composer was not identified");
    let final_text = "If it rains, we can stay inside.";
    delivery::insert(&s, "", final_text, None).unwrap();
    wait_for("Electron to receive one complete sentence", || text(app) == format!("CommaBird composer | {final_text}"));
    wait_for("the clipboard receipt", || s.receipt.allows_undo());
    assert_eq!(text(app), format!("CommaBird composer | {final_text}"));
    eprintln!("Electron received the complete first sentence after Right Ctrl was released during lookup");

    // A second dictation in the same composer must replace just the live
    // suffix. Check the editor itself: a clipboard read alone cannot prove
    // that the comma landed, or that the first sentence survived.
    let live = during_input(false);
    let draft = " When it clears we can go";
    let polished = " When it clears, we can go outside.";
    let received = || text(app).replace('\u{a0}', " ");
    paste::paste_within(draft, true, paste::Stage::Draft, &live.receipt, || live.target.can_insert(true)).unwrap();
    wait_for("Electron to show the live draft", || received() == format!("CommaBird composer | {final_text}{draft}"));
    let result = delivery::insert(&live, draft, polished, Some(" outside."));
    assert_eq!(result.as_deref(), Ok(polished));
    let expected = format!("CommaBird composer | {final_text}{polished}");
    wait_for("the corrected second sentence", || received() == expected);
    wait_for("the live correction receipt", || live.receipt.allows_undo());
    assert_eq!(received(), expected);
    eprintln!("Electron kept the first sentence and corrected the second after pointer movement during lookup");

    unsafe { PostMessageW(Some(app), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap() };
    wait_for("the test app to exit", || composer.0.try_wait().unwrap().is_some());
}

#[test]
#[ignore = "sends real keystrokes and changes the clipboard, for disposable Windows runners only"]
fn paste_and_replace() {
    assert_eq!(std::env::var("COMMABIRD_DISPOSABLE_WINDOWS_DESKTOP").as_deref(), Ok("1"));
    let (app, first, second) = editor();
    let mut clipboard = arboard::Clipboard::new().unwrap();
    clipboard.set_text("original").unwrap();
    let saved = |s: &Session| {
        wait_for("the read and restore", || s.receipt.allows_undo());
        assert_eq!(arboard::Clipboard::new().unwrap().get_text().unwrap(), "original");
    };

    wait_for("the focused first edit control", || focused(app, first));
    let single = session();
    first_paste(&single, app, first, "Notes: ");
    wait_for("one completed paste", || text(first) == "Notes: ");
    saved(&single);
    let set_range = |start, end| unsafe {
        SendMessageW(first, EM_SETSEL, Some(WPARAM(start)), Some(LPARAM(end)));
    };
    set_range(2, 2);
    assert_eq!(single.target.before_edit(30).as_deref(), Some("No"));
    set_range(1, 4);
    assert!(!single.target.can_insert(true));
    assert!(single.target.before_edit(30).is_none());
    set_range(7, 7);

    let live = session();
    let draft = "if it rains we can stay";
    let final_text = "If it rains, we can stay inside.";
    paste::paste_within(draft, true, paste::Stage::Draft, &live.receipt, || live.target.can_insert(true)).unwrap();
    wait_for("the live draft", || text(first) == format!("Notes: {draft}"));
    assert!(live.target.has_field(), "Windows did not identify the focused edit control");
    let result = delivery::insert(&live, draft, final_text, Some(" inside."));
    assert_eq!(result.as_deref(), Ok(final_text));
    saved(&live);
    assert_eq!(text(first), format!("Notes: {final_text}"));

    let stale = session();
    assert!(stale.target.current() && stale.target.has_field());
    // Also move immediately after key-down, before waiting for UIA.
    let just_started = session();
    unsafe { PostMessageW(Some(app), WM_APP, WPARAM(0), LPARAM(0)).unwrap() };
    wait_for("focus in the other field", || focused(app, second));
    assert!(delivery::insert(&just_started, "", "late focus", None).is_err());
    assert!(delivery::insert(&stale, "", "wrong field", None).is_err());
    assert!(!stale.target.without_initial_field().current());
    assert_eq!(text(second), "");
    assert_eq!(text(first), format!("Notes: {final_text}"));
    assert_eq!(clipboard.get_text().unwrap(), "original");

    // Finish a short utterance before a cold accessibility provider answers.
    // The second box is empty and still has the same independently verified
    // native focus. A single paste must land here with no retries.
    let delayed = |secs| session_at(Destination::deferred_capture(move || {
        std::thread::sleep(Duration::from_secs(secs));
    }));
    let slow = delayed(1);
    first_paste(&slow, app, second, "Yes, please.");
    saved(&slow);
    assert!(slow.target.has_field());
    assert_eq!(text(second), "Yes, please.");
    assert_eq!(text(first), format!("Notes: {final_text}"));
    eprintln!("A one-second first lookup delivered exactly once to the original empty control");

    // Never turn a delayed answer into permission to replace a selection.
    unsafe { SendMessageW(second, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(3))) };
    let selected = delayed(1);
    assert!(delivery::insert(&selected, "", "replacement", None).is_err());
    assert!(selected.target.has_field());
    assert_eq!(text(second), "Yes, please.");
    unsafe { SendMessageW(second, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(0))) };

    // Change controls after the ordinary retries, before the initial
    // provider answers. Never rebind the pending paste to the first box.
    let handles = [app, first].map(|hwnd| hwnd.0 as usize);
    let moving = session_at(Destination::deferred_capture(move || {
        std::thread::sleep(Duration::from_millis(700));
        let [window, next] = handles.map(|id| HWND(id as _));
        unsafe { PostMessageW(Some(window), WM_APP, WPARAM(1), LPARAM(0)).unwrap() };
        wait_for("the requested focus change", || focused(window, next));
    }));
    assert!(delivery::insert(&moving, "", "changed field", None).is_err());
    wait_for("focus back in the first control", || focused(app, first));
    assert_eq!(text(second), "Yes, please.");
    assert_eq!(text(first), format!("Notes: {final_text}"));
    assert_eq!(clipboard.get_text().unwrap(), "original");

    // Outlasting the original three-second watch must still stop delivery.
    let stalled = delayed(4);
    assert!(delivery::insert(&stalled, "", "timeout", None).is_err());
    assert!(focused(app, first));
    assert_eq!(text(second), "Yes, please.");
    assert_eq!(text(first), format!("Notes: {final_text}"));
    assert_eq!(clipboard.get_text().unwrap(), "original");
    eprintln!("Selection, delayed field change and timeout kept both fields and the clipboard intact");
    unsafe { PostMessageW(Some(app), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap() };
}
