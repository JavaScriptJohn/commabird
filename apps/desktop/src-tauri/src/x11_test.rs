//! A real X11 selection and paste shortcut, inside a private Xvfb server.
//! The parent never opens the developer's display or clipboard.

use crate::{cliptx::Receipt, destination::Destination, edits, paste, x11, x11clip};
use std::cell::Cell;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, InputFocus, KeyButMask, PropMode, WindowClass,
};
use x11rb::protocol::Event;
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::CURRENT_TIME;

fn wait(seconds: u64, mut condition: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(seconds);
    while !condition() {
        assert!(Instant::now() < until, "timed out waiting for X11");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
#[ignore = "needs xvfb-run and xauth"]
fn paste_and_restore() {
    const CHILD: &str = "COMMABIRD_PRIVATE_XVFB";
    if std::env::var_os(CHILD).is_none() {
        let status = Command::new("xvfb-run")
            .arg("-a")
            .arg(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "x11_test::paste_and_restore"])
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .env(CHILD, "1")
            .status()
            .expect("install xvfb and xauth");
        assert!(status.success());
        return;
    }
    let (conn, screen) = x11::connect().unwrap();
    let root = conn.setup().roots[screen].root;
    let atom = |name| x11::atom(&conn, name).unwrap();
    let active = atom("_NET_ACTIVE_WINDOW");
    let clipboard = atom("CLIPBOARD");
    let utf8 = atom("UTF8_STRING");
    let property = atom("COMMABIRD_TEST_RESULT");
    // Refuse to send any keys or take the clipboard on a populated display.
    assert!(conn.query_tree(root).unwrap().reply().unwrap().children.is_empty());
    assert_eq!(conn.get_selection_owner(clipboard).unwrap().reply().unwrap().owner, x11rb::NONE);
    assert!(x11::front().is_none());

    let window = || {
        let w = conn.generate_id().unwrap();
        let attrs = CreateWindowAux::new().event_mask(EventMask::KEY_PRESS);
        conn.create_window(0, w, root, 0, 0, 100, 100, 0, WindowClass::INPUT_OUTPUT, 0, &attrs).unwrap().check().unwrap();
        conn.map_window(w).unwrap().check().unwrap();
        w
    };
    let (editor, other) = (window(), window());
    let focus = |w| {
        conn.change_property32(PropMode::REPLACE, root, active, AtomEnum::WINDOW, &[w]).unwrap().check().unwrap();
        conn.set_input_focus(InputFocus::PARENT, w, CURRENT_TIME).unwrap().check().unwrap();
        assert_eq!(conn.get_input_focus().unwrap().reply().unwrap().focus, w);
    };
    // Xvfb may announce its initial keyboard map on the first key.
    let event = || loop {
        match conn.poll_for_event().unwrap() {
            Some(Event::MappingNotify(_)) => continue,
            next => break next,
        }
    };
    let read = |w| {
        conn.convert_selection(w, clipboard, utf8, property, CURRENT_TIME).unwrap();
        conn.flush().unwrap();
        wait(2, || match event() {
            Some(Event::SelectionNotify(e)) => {
                assert_eq!((e.requestor, e.property), (w, property));
                true
            }
            None => false,
            other => panic!("unexpected event while reading: {other:?}"),
        });
        let value = conn.get_property(true, w, property, utf8, 0, 4096).unwrap().reply().unwrap().value;
        String::from_utf8(value).unwrap()
    };
    let expect_shortcut = |terminal: bool| {
        wait(2, || match event() {
            Some(Event::KeyPress(key)) => {
                assert_eq!(key.event, editor);
                let map = conn.get_keyboard_mapping(key.detail, 1).unwrap().reply().unwrap();
                if matches!(map.keysyms[0], x11::XK_CONTROL_L | x11::XK_SHIFT_L) {
                    return false;
                }
                assert_eq!(map.keysyms[0], x11::XK_V);
                assert!(key.state.contains(KeyButMask::CONTROL));
                assert_eq!(key.state.contains(KeyButMask::SHIFT), terminal);
                true
            }
            None => false,
            other => panic!("unexpected event during paste: {other:?}"),
        });
    };

    let expect_paste = || expect_shortcut(false);
    focus(editor);
    let target = Destination::capture();
    wait(2, || target.current());
    // Even before the user has copied anything, a read is required.
    let empty = Arc::new(Receipt::default());
    paste::paste_within("first", true, paste::Stage::Final, &empty, || target.current()).unwrap();
    expect_paste();
    assert!(!empty.allows_undo());
    assert_eq!(read(editor), "first");
    wait(2, || empty.allows_undo());
    assert!(!x11clip::holds_dictation());
    assert_eq!(read(editor), "first");

    paste::copy("original").unwrap();
    // A held Shift blocks an ordinary draft. It is part of a terminal's
    // Ctrl+Shift+V, so that same recording can continue there.
    let min = conn.setup().min_keycode;
    let keys = conn.get_keyboard_mapping(min, conn.setup().max_keycode - min + 1).unwrap().reply().unwrap();
    let shift = min + keys.keysyms.chunks(keys.keysyms_per_keycode as usize)
        .position(|row| row[0] == x11::XK_SHIFT_L).unwrap() as u8;
    conn.xtest_fake_input(2, shift, 0, root, 0, 0, 0).unwrap().check().unwrap();
    assert!(x11::shift_held());
    assert!(matches!(event(), Some(Event::KeyPress(k)) if k.detail == shift));
    let terminal = Arc::new(Receipt::default());
    assert!(paste::paste_within("skipped", true, paste::Stage::Draft, &terminal, || target.current()).is_err());
    assert_eq!(read(editor), "original");
    conn.change_property8(PropMode::REPLACE, editor, AtomEnum::WM_CLASS, AtomEnum::STRING, b"xterm\0XTerm\0").unwrap().check().unwrap();
    paste::paste_within("terminal", true, paste::Stage::Final, &terminal, || target.current()).unwrap();
    expect_shortcut(true);
    assert!(x11::shift_held());
    conn.xtest_fake_input(3, shift, 0, root, 0, 0, 0).unwrap().check().unwrap();
    assert_eq!(read(editor), "terminal");
    wait(2, || terminal.allows_undo());
    assert_eq!(read(editor), "original");
    conn.delete_property(editor, AtomEnum::WM_CLASS.into()).unwrap().check().unwrap();

    let receipt = Arc::new(Receipt::default());
    let text = "hello 👩🏽‍💻";
    paste::paste_within(text, true, paste::Stage::Draft, &receipt, || target.current()).unwrap();
    expect_paste();
    assert!(!receipt.allows_undo());
    // A slow app can exceed the live writer's budget. At key-up, wait
    // for that read instead of assuming the draft never reached the app.
    assert!(!receipt.ready_for_next());
    std::thread::scope(|s| {
        let final_check = s.spawn(|| receipt.ready_for_final());
        std::thread::sleep(Duration::from_millis(400));
        assert!(!final_check.is_finished());
        assert_eq!(read(editor), text);
        assert!(final_check.join().unwrap());
    });
    assert!(receipt.ready_for_next());
    // A second piece can arrive inside the quiet period after a read.
    // Only the user's original text should go back after the last piece.
    paste::paste_within(" second", true, paste::Stage::Final, &receipt, || target.can_insert(true)).unwrap();
    expect_paste();
    assert_eq!(read(editor), " second");
    wait(2, || receipt.allows_undo());
    assert!(!x11clip::holds_dictation());
    assert_eq!(read(editor), "original");
    // A window ID alone cannot confirm which text field would be erased.
    edits::delivered(Some(text), &target, &receipt, false);
    assert!(edits::undo(&target).is_err());
    assert!(event().is_none());

    // Change windows after putting the text on the clipboard, before Ctrl+V.
    let first = Cell::new(true);
    let blocked = Arc::new(Receipt::default());
    let result = paste::paste_within("wrong window", true, paste::Stage::Draft, &blocked, || {
        if !first.replace(false) { focus(other); }
        target.current()
    });
    assert!(result.is_err());
    wait(2, || !x11clip::holds_dictation());
    assert!(!blocked.allows_undo());
    assert!(event().is_none());
    assert_eq!(read(other), "original");

    // A live draft that never got a shortcut must not block the completed
    // text in the original window, even after the clipboard was restored.
    focus(editor);
    paste::paste_within("final, once", true, paste::Stage::Final, &blocked, || target.current()).unwrap();
    expect_paste();
    assert_eq!(read(editor), "final, once");
    wait(2, || blocked.allows_undo());
    assert!(event().is_none());
    assert_eq!(read(editor), "original");

    // The first words already landed. If a later draft is skipped after
    // publication, we can still finish without replaying the first words.
    let partial = Arc::new(Receipt::default());
    paste::paste_within("If it rains", true, paste::Stage::Draft, &partial, || target.current()).unwrap();
    expect_paste();
    assert_eq!(read(editor), "If it rains");
    let first = Cell::new(true);
    let skipped = paste::paste_within(" we can", true, paste::Stage::Draft, &partial, || first.replace(false));
    assert!(skipped.is_err());
    assert!(event().is_none());
    assert_eq!(read(editor), "original");
    paste::paste_within(", we can stay inside.", true, paste::Stage::Final, &partial, || target.current()).unwrap();
    expect_paste();
    assert_eq!(read(editor), ", we can stay inside.");
    wait(2, || partial.allows_undo());
    assert!(event().is_none());
    assert_eq!(read(editor), "original");

    // An app that ignores the shortcut never authorizes undo.
    let missed = Arc::new(Receipt::default());
    paste::paste_within("unread", true, paste::Stage::Draft, &missed, || target.current()).unwrap();
    expect_paste();
    assert!(paste::paste_within("later piece", true, paste::Stage::Final, &missed, || target.current()).is_err());
    assert!(conn.poll_for_event().unwrap().is_none());
    wait(8, || !x11clip::holds_dictation());
    assert!(!missed.allows_undo());
    assert_eq!(read(editor), "original");

    let keep = Arc::new(Receipt::default());
    paste::paste_within("leave this", false, paste::Stage::Final, &keep, || target.current()).unwrap();
    expect_paste();
    assert!(!keep.allows_undo());
    assert_eq!(read(editor), "leave this");
    wait(2, || keep.allows_undo());
    assert!(!x11clip::holds_dictation());
    assert_eq!(read(editor), "leave this");

    // A new clipboard owner always wins, even during the quiet period
    // between a successful read and the deferred restore.
    let taken = Arc::new(Receipt::default());
    paste::paste_within("one more", true, paste::Stage::Final, &taken, || target.current()).unwrap();
    expect_paste();
    assert_eq!(read(editor), "one more");
    conn.set_selection_owner(other, clipboard, CURRENT_TIME).unwrap().check().unwrap();
    wait(2, || taken.allows_undo());
    assert_eq!(conn.get_selection_owner(clipboard).unwrap().reply().unwrap().owner, other);

    // If another program takes the clipboard during the last field
    // check, no shortcut should paste that program's content.
    paste::copy("original").unwrap();
    wait(2, || match event() {
        Some(Event::SelectionClear(e)) => e.owner == other && e.selection == clipboard,
        None => false,
        other => panic!("unexpected event on clipboard handoff: {other:?}"),
    });
    let first = Cell::new(true);
    let replaced = Arc::new(Receipt::default());
    let result = paste::paste_within("not their copy", true, paste::Stage::Draft, &replaced, || {
        if !first.replace(false) {
            conn.set_selection_owner(other, clipboard, CURRENT_TIME).unwrap().check().unwrap();
        }
        target.current()
    });
    assert!(result.is_err());
    assert!(replaced.clipboard_taken());
    assert!(!replaced.ready_for_final());
    assert!(!replaced.allows_undo());
    assert!(event().is_none());
    assert_eq!(conn.get_selection_owner(clipboard).unwrap().reply().unwrap().owner, other);
}
