//! Where one dictation began. A foreground window is sufficient for an
//! ordinary paste in apps without field information. Erasing text always
//! needs a positively identified field and a separate check of its contents.

use std::sync::{Arc, OnceLock};
#[cfg(windows)]
use std::time::{Duration, Instant};

#[cfg(windows)]
const FIRST_LOOKUP_LIMIT: Duration = Duration::from_secs(3);

#[cfg(any(windows, test))]
const FOCUS_RETRIES_MS: [u64; 5] = [35, 65, 100, 150, 150];

#[cfg(windows)]
#[derive(Debug, PartialEq)]
pub(crate) enum FirstPaste {
    Normal,
    CaretOnly,
    Stop,
}

#[cfg(windows)]
impl FirstPaste {
    fn late(focus: Option<&Focus>, control: Option<usize>) -> Self {
        match focus {
            Some(Focus::Element(_)) => Self::CaretOnly,
            Some(Focus::NativeEdit(hwnd)) if control == Some(*hwnd) => Self::CaretOnly,
            _ => Self::Stop,
        }
    }
}

#[cfg(target_os = "macos")]
type Focus = crate::axmac::Focus;
#[cfg(windows)]
#[derive(Debug, PartialEq)]
enum Focus {
    Element(Vec<i32>),
    NativeEdit(usize),
    // Chrome can expose only its non-editable host on the first call.
    Pane(Vec<i32>),
    Other(Vec<i32>),
    // A positive selection must stop a continuation immediately. It is
    // different from a UI Automation provider not answering.
    Selection,
    // Focus could not be confirmed during the initial lookup. Never treat a
    // lost identity as an application with no accessibility support.
    Interrupted,
}
#[cfg(not(any(windows, target_os = "macos")))]
type Focus = ();

#[derive(Clone)]
pub struct Destination {
    window: Option<usize>,
    #[cfg(windows)]
    control: Option<usize>,
    #[cfg(windows)]
    lookup_deadline: Instant,
    // Unset while the accessibility query is still in flight. Some apps
    // (including games) expose no focused element at all.
    focus: Arc<OnceLock<Option<Focus>>>,
}

impl Destination {
    /// Take the foreground identity immediately. Asking the app about its
    /// elements can be slow, so do that in parallel with opening the mic.
    pub fn capture() -> Self {
        Self::capture_with(|| {})
    }

    fn capture_with(_before_lookup: impl FnOnce() + Send + 'static) -> Self {
        #[cfg(windows)]
        let lookup_deadline = Instant::now() + FIRST_LOOKUP_LIMIT;
        #[cfg(windows)]
        let input = last_input();
        let window = foreground();
        let target = Self {
            window,
            #[cfg(windows)]
            control: window.and_then(focused_control),
            #[cfg(windows)]
            lookup_deadline,
            focus: Arc::new(OnceLock::new()),
        };
        #[cfg(any(windows, target_os = "macos"))]
        {
            let start = target.clone();
            std::thread::spawn(move || {
                if start.original_target() {
                    // Already off the hotkey thread. A browser's first UIA
                    // response can take much longer than a later read. Keep
                    // the original query alive instead of turning a timeout
                    // into permission to paste anywhere in this window.
                    #[cfg(windows)]
                    let focus = initial_focus::identify(&start, input, _before_lookup);
                    #[cfg(target_os = "macos")]
                    let focus = start.window.and_then(|window| read_focus(window, false));
                    if start.original_target() {
                        let _ = start.focus.set(focus);
                    }
                }
                // A lost target must also complete the pending decision. A
                // later return to the same window cannot restart the lookup.
                #[cfg(windows)]
                if start.focus.get().is_none() {
                    let _ = start.focus.set(Some(Focus::Interrupted));
                }
            });
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        let _ = target.focus.set(None);
        target
    }

    /// Hold the first lookup open until the test has actually released
    /// the talk key or switched fields. Do not depend on machine speed.
    #[cfg(all(test, windows))]
    pub(crate) fn capture_during(action: impl FnOnce()) -> Self {
        let (armed, ready) = std::sync::mpsc::channel();
        let (done, resume) = std::sync::mpsc::channel();
        let target = Self::capture_with(move || {
            armed.send(()).unwrap();
            resume.recv_timeout(Duration::from_secs(20)).unwrap();
        });
        ready.recv_timeout(Duration::from_secs(10)).expect("window lost before lookup");
        action();
        done.send(()).unwrap();
        target
    }

    /// Model a provider that only started answering after the first lookup.
    #[cfg(all(test, windows))]
    pub(crate) fn without_initial_field(&self) -> Self {
        Self { focus: Arc::new(OnceLock::from(None)), ..self.clone() }
    }

    /// Delay only the first UIA response, with the real input and focus
    /// observers armed. Subsequent checks must still query the actual editor.
    #[cfg(all(test, windows))]
    pub(crate) fn deferred_capture(before_lookup: impl FnOnce() + Send + 'static) -> Self {
        Self::capture_with(before_lookup)
    }

    /// In the isolated browser and Electron fixtures, move to the next field
    /// before the provider answers. Check the completed decision, since a
    /// lookup that's still pending can also give a temporary negative result.
    #[cfg(all(test, windows))]
    pub(crate) fn assert_tab_cancels(wait_for_field: impl FnOnce()) {
        use windows::Win32::UI::Input::KeyboardAndMouse::*;
        assert_eq!(std::env::var("COMMABIRD_DISPOSABLE_WINDOWS_DESKTOP").as_deref(), Ok("1"));
        let target = Self::capture_during(|| {
            let tab = |flags| INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VK_TAB, dwFlags: flags, ..Default::default() } },
            };
            let keys = [tab(KEYBD_EVENT_FLAGS(0)), tab(KEYEVENTF_KEYUP)];
            assert_eq!(unsafe { SendInput(&keys, std::mem::size_of::<INPUT>() as i32) }, 2);
            wait_for_field();
        });
        let start = std::time::Instant::now();
        while target.focus.get().is_none() && start.elapsed() < Duration::from_secs(4) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(target.same_window());
        assert!(matches!(target.focus.get(), Some(Some(Focus::Interrupted))), "Tab did not interrupt lookup");
        assert!(!target.current() && target.nearby().is_none());
        eprintln!("Moving to a different field during lookup blocked both paste and screen context");
    }

    pub fn same_window(&self) -> bool {
        self.window.is_some() && self.window == foreground()
    }

    /// UI Automation may answer for a different child of the same window
    /// if the user tabs during the first query. A known change of native
    /// control invalidates that answer, even if its UIA ID stays stable.
    pub(crate) fn original_target(&self) -> bool {
        if !self.same_window() { return false; }
        #[cfg(windows)]
        if let Some(control) = self.control {
            if self.window.and_then(focused_control).is_some_and(|now| now != control) {
                return false;
            }
        }
        true
    }

    pub fn has_field(&self) -> bool {
        #[cfg(target_os = "macos")]
        return self.focus.get().is_some_and(|focus| focus.as_ref().is_some_and(Focus::has_field));
        #[cfg(windows)]
        return self.focus.get().is_some_and(|f| matches!(f, Some(Focus::Element(_) | Focus::NativeEdit(_) | Focus::Other(_))));
        #[cfg(not(any(windows, target_os = "macos")))]
        false
    }

    /// Check after any wait for a provider, the clipboard or held keys.
    pub fn current(&self) -> bool {
        self.can_insert(false)
    }

    /// A very short dictation can finish before the original UIA worker.
    /// Wait outside the clipboard lock and only for that worker. This never
    /// grants a paste by itself: can_insert still rechecks at dispatch.
    #[cfg(windows)]
    pub(crate) fn first_paste(&self) -> FirstPaste {
        if self.focus.get().is_some() { return FirstPaste::Normal; }
        let usual = Instant::now() + Duration::from_millis(FOCUS_RETRIES_MS.iter().sum());
        loop {
            if !self.original_target() {
                crate::diag::log("paste check: original window or control changed");
                return FirstPaste::Stop;
            }
            let now = Instant::now();
            if now >= self.lookup_deadline {
                crate::diag::log("paste check: initial focus unavailable");
                return FirstPaste::Stop;
            }
            if let Some(focus) = self.focus.get() {
                if now <= usual { return FirstPaste::Normal; }
                // Extra time is only for a confirmed editor, never a
                // window-only fallback or overwriting a new selection.
                let decision = FirstPaste::late(focus.as_ref(), self.control);
                if decision == FirstPaste::Stop {
                    crate::diag::log("paste check: original focus lost or unconfirmed during lookup");
                }
                return decision;
            }
            std::thread::sleep((self.lookup_deadline - now).min(Duration::from_millis(20)));
        }
    }

    /// The first paste can intentionally replace a selection. Later pieces
    /// must never overwrite a new selection while a person is dictating.
    pub fn can_insert(&self, continuing: bool) -> bool {
        let Some(window) = self.window.filter(|_| self.original_target()) else {
            crate::diag::log("paste check: original window or control changed");
            return false;
        };
        // A short recording can finish before the original query returns.
        // Wait for that query. Never capture a new target at key-up.
        #[cfg(windows)]
        let captured = self.focus.get().or_else(|| retry_focus(|| self.original_target(), || self.focus.get()));
        #[cfg(not(windows))]
        let captured = self.focus.get();
        let Some(captured) = captured else {
            crate::diag::log("paste check: initial focus unavailable");
            return false;
        };
        #[cfg(windows)]
        if matches!(captured, Some(Focus::Interrupted)) {
            crate::diag::log("paste check: original focus lost or unconfirmed during lookup");
            return false;
        }
        // With no accessibility support, a normal insert can still work in
        // the same window. This case never qualifies for an erase.
        if captured.is_none() {
            #[cfg(windows)]
            if !matches!(observe_focus(continuing), Ok(None)) || !self.original_target() {
                // We can't prove a newly visible field is the original one.
                // A timeout is also insufficient evidence for a blind paste.
                crate::diag::log("paste check: could not confirm a window-only destination");
                return false;
            }
            #[cfg(windows)]
            if let Some(control) = self.control {
                // Some Windows apps expose a native child control but no
                // UIA field. A control alone can never authorize deletion.
                let now = retry_focus(|| self.same_window(), || focused_control(window));
                if now != Some(control) {
                    crate::diag::log("paste check: native control changed or unavailable");
                    return false;
                }
            }
            return true;
        }
        #[cfg(windows)]
        let now = retry_focus(|| self.original_target(), || read_focus(window, continuing));
        #[cfg(not(windows))]
        let now = read_focus(window, continuing);
        // A Mac app can name its window but no field at the start. Its
        // field may appear by key-up (see `Focus::admits_insert`).
        #[cfg(target_os = "macos")]
        let fits = captured.as_ref().zip(now.as_ref()).is_some_and(|(start, now)| start.admits_insert(now));
        #[cfg(not(target_os = "macos"))]
        let fits = known_match(captured.as_ref(), now.as_ref());
        if !self.same_window() || !fits {
            crate::diag::log(if now.is_none() {
                "paste check: could not confirm the focused field"
            } else {
                "paste check: field, window or selection changed"
            });
            return false;
        }
        true
    }

    pub fn same_field(&self, other: &Self) -> bool {
        self.has_field() && self.window == other.window
            && known_match(self.focus.get().and_then(Option::as_ref), other.focus.get().and_then(Option::as_ref))
    }

    /// Only called when screen context is enabled. Avoid racing a browser's
    /// first Windows accessibility lookup with another query for the text.
    /// If the field isn't known in time, skip hints for this dictation.
    pub(crate) fn nearby(&self) -> Option<crate::context::Nearby> {
        #[cfg(windows)]
        if !self.current() || !self.has_field() { return None; }
        let near = crate::context::nearby();
        self.current().then_some(near)
    }

    /// A read is usable for editing only with a stable target on both
    /// sides of the accessibility call and a single unselected caret.
    pub fn before_edit(&self, look: usize) -> Option<String> {
        if !self.has_field() || !self.current() {
            return None;
        }
        // On Windows the text and caret are separate accessibility reads.
        // They can briefly disagree while the editor applies a batch. A
        // retry requires the same field and a collapsed selection throughout.
        #[cfg(windows)]
        return retry_missing(&[35], || self.can_insert(true), || crate::context::before_cursor(look));
        #[cfg(not(windows))]
        {
            let text = crate::context::before_cursor(look)?;
            self.can_insert(true).then_some(text)
        }
    }
}

fn known_match<T: PartialEq>(captured: Option<&T>, current: Option<&T>) -> bool {
    matches!((captured, current), (Some(a), Some(b)) if a == b)
}

/// Windows can miss several focus queries as an editor redraws. Retry
/// only the observation, never a shortcut or an edit. A different field
/// or a selection is a definite answer, even on a later attempt.
#[cfg(any(windows, test))]
fn retry_focus<T>(still_valid: impl Fn() -> bool, read: impl FnMut() -> Option<T>) -> Option<T> {
    retry_missing(&FOCUS_RETRIES_MS, still_valid, read)
}

#[cfg(any(windows, test))]
fn retry_missing<T>(delays_ms: &[u64], mut still_valid: impl FnMut() -> bool, mut read: impl FnMut() -> Option<T>) -> Option<T> {
    use std::time::{Duration, Instant};
    let start = Instant::now();
    let mut answer = read();
    for &ms in delays_ms {
        if answer.is_some() || !still_valid() { break; }
        // A blocking provider call also spends the retry budget.
        let delay = Duration::from_millis(ms);
        if start.elapsed() + delay > Duration::from_millis(550) { break; }
        std::thread::sleep(delay);
        if !still_valid() { return None; }
        answer = read();
    }
    answer.filter(|_| still_valid())
}

#[cfg(windows)]
fn last_input() -> Option<u32> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut info = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, ..Default::default() };
    unsafe { GetLastInputInfo(&mut info) }.as_bool().then_some(info.dwTime)
}

/// A browser may not publish a focus event until its accessibility tree
/// is active. During that first lookup, also guard against a new key press
/// or click. Key releases and pointer motion alone do not retarget a paste.
#[cfg(windows)]
mod initial_focus {
    use super::{last_input, resolve_initial, runtime_id, Destination, Focus};
    use std::cell::Cell;
    use std::os::windows::io::AsRawHandle;
    use std::time::Instant;
    use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, WAIT_OBJECT_0, WPARAM};
    use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
    use windows::Win32::UI::WindowsAndMessaging::*;

    // All callbacks run on this capture's own worker. Record only why
    // the guard stopped, never a key, coordinates or field contents.
    thread_local! {
        static PRESS: Cell<Option<&'static str>> = const { Cell::new(None) };
        static FOCUS_EVENT: Cell<bool> = const { Cell::new(false) };
    }

    unsafe extern "system" fn changed(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
        // Chrome can announce an already focused editor as its accessibility
        // tree starts. A notification must never mask a click or key press.
        FOCUS_EVENT.set(true);
    }

    unsafe extern "system" fn pressed(code: i32, msg: WPARAM, data: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 {
            match msg.0 as u32 {
                WM_KEYDOWN | WM_SYSKEYDOWN => {
                    // Alt/Win release emits an inert event to keep menus
                    // closed. Only inspect the marker on our own event.
                    if (*(data.0 as *const KBDLLHOOKSTRUCT)).dwExtraInfo != super::MENU_MASK {
                        PRESS.set(Some("a new key was pressed"));
                    }
                }
                WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN => {
                    PRESS.set(Some("a pointer button was pressed"));
                }
                _ => {}
            }
        }
        CallNextHookEx(None, code, msg, data)
    }

    struct Watch {
        focus: HWINEVENTHOOK,
        keyboard: Option<HHOOK>,
        mouse: Option<HHOOK>,
    }

    impl Watch {
        fn start(window: usize) -> Self {
            let mut pid = 0;
            unsafe {
                // Establish the queue before requesting notifications.
                let _ = PeekMessageW(&mut MSG::default(), None, 0, 0, PM_NOREMOVE);
                GetWindowThreadProcessId(HWND(window as _), Some(&mut pid));
                let focus = if pid == 0 { HWINEVENTHOOK::default() } else {
                    SetWinEventHook(EVENT_OBJECT_FOCUS, EVENT_OBJECT_FOCUS, None, Some(changed), pid, 0, WINEVENT_OUTOFCONTEXT)
                };
                let keyboard = SetWindowsHookExW(WH_KEYBOARD_LL, Some(pressed), None, 0).ok();
                let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(pressed), None, 0).ok();
                Self { focus, keyboard, mouse }
            }
        }
    }

    impl Drop for Watch {
        fn drop(&mut self) {
            unsafe {
                for hook in [self.keyboard, self.mouse].into_iter().flatten() {
                    let _ = UnhookWindowsHookEx(hook);
                }
                if !self.focus.0.is_null() { let _ = UnhookWinEvent(self.focus); }
            }
        }
    }

    // Keep the hook thread responsive even if UIA stalls. Never leave
    // observers installed for the length of a recording or a hung query.
    fn wait_for_lookup<T>(query: &std::thread::JoinHandle<T>, end: Instant) -> bool {
        let handle = HANDLE(query.as_raw_handle());
        loop {
            let remaining = end.saturating_duration_since(Instant::now()).as_millis() as u32;
            if remaining == 0 { return false; }
            let wake = unsafe { MsgWaitForMultipleObjects(Some(&[handle]), false, remaining, QS_ALLINPUT) };
            unsafe { let _ = PeekMessageW(&mut MSG::default(), None, 0, 0, PM_NOREMOVE); }
            if wake == WAIT_OBJECT_0 { return true; }
            if wake.0 != WAIT_OBJECT_0.0 + 1 { return false; }
        }
    }

    fn interrupted(reason: &str) -> Option<Focus> {
        crate::diag::log(&format!("paste check: initial lookup stopped because {reason}"));
        Some(Focus::Interrupted)
    }

    // Only the transition from a non-editable host to its first editor
    // can explain an initial focus event. Confirm that exact editor again
    // without accepting a different element during confirmation.
    fn lookup(unchanged: impl Fn() -> bool, mut read: impl FnMut() -> Option<Focus>) -> (Option<Focus>, bool) {
        let mut saw_host = false;
        let mut observe = || {
            let answer = read();
            saw_host |= matches!(answer, Some(Focus::Pane(_)));
            answer
        };
        let resolved = resolve_initial(observe(), &unchanged, observe);
        if saw_host && matches!(resolved, Some(Focus::Element(_))) {
            let confirmation = super::retry_focus(unchanged, read);
            if confirmation != resolved { return (Some(Focus::Interrupted), false); }
            return (resolved, true);
        }
        (resolved, false)
    }

    fn interruption(confirmed_startup: bool) -> Option<&'static str> {
        PRESS.get().or_else(|| {
            (FOCUS_EVENT.get() && !confirmed_startup).then_some("the app reported a focus change")
        })
    }

    pub(super) fn identify(target: &Destination, input: Option<u32>, before_lookup: impl FnOnce() + Send + 'static) -> Option<Focus> {
        let watch = Watch::start(target.window?);
        let armed = input.is_some() && input == last_input();
        let start = target.clone();
        let query = std::thread::spawn(move || {
            before_lookup();
            lookup(|| start.original_target(), || runtime_id(false))
        });
        if !wait_for_lookup(&query, target.lookup_deadline) {
            return interrupted("the accessibility query timed out or could not be observed");
        }
        let (resolved, confirmed_startup) = query.join().unwrap_or((Some(Focus::Interrupted), false));
        let covered = watch.keyboard.is_some() && watch.mouse.is_some() && !watch.focus.0.is_null();
        drop(watch);
        // A native EDIT has an independent handle recorded at key-down.
        if matches!(&resolved, Some(Focus::NativeEdit(hwnd)) if Some(*hwnd) == target.control) {
            return resolved;
        }
        // If coverage was incomplete or no field was identified, a changed
        // input timestamp is still ambiguous. Do not fall back to a window.
        if !armed { return interrupted("input changed before focus tracking started"); }
        if let Some(reason) = interruption(confirmed_startup) { return interrupted(reason); }
        let field = matches!(resolved, Some(Focus::Element(_) | Focus::NativeEdit(_) | Focus::Other(_)));
        if (!covered || !field) && input != last_input() {
            return interrupted(if !covered { "focus tracking was unavailable" } else { "the app did not identify a field" });
        }
        resolved
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn chrome_announcing_its_first_editor_does_not_cancel_capture() {
            // First Windows run: pane, pane, edit and a focus notification.
            let pane = || Some(Focus::Pane(vec![1]));
            let edit = || Some(Focus::Element(vec![2]));
            let mut replies = [pane(), pane(), edit(), edit()].into_iter();
            let (field, confirmed) = lookup(|| true, || replies.next().unwrap());
            assert_eq!(field, edit());
            assert!(confirmed);
            FOCUS_EVENT.set(true);
            assert_eq!(interruption(confirmed), None);
            // A real press followed by an announcement must still cancel.
            PRESS.set(Some("click"));
            FOCUS_EVENT.set(true);
            assert_eq!(interruption(confirmed), Some("click"));
            PRESS.set(None);
            assert!(interruption(false).is_some());
            FOCUS_EVENT.set(false);
        }

        #[test]
        fn startup_cannot_adopt_another_field_or_override_an_identified_one() {
            let mut replies = [Some(Focus::Pane(vec![1])), Some(Focus::Element(vec![2])), Some(Focus::Element(vec![3]))].into_iter();
            assert_eq!(lookup(|| true, || replies.next().unwrap()), (Some(Focus::Interrupted), false));
            let mut replies = [Some(Focus::Element(vec![2]))].into_iter();
            assert_eq!(lookup(|| true, || replies.next().unwrap()), (Some(Focus::Element(vec![2])), false));
        }
    }
}

/// Private marker for the inert, injected key in singlekey::mask_menu.
#[cfg(windows)]
pub(crate) const MENU_MASK: usize = 0x5359_534D;

/// Only at key-down, while the browser activates its accessibility tree.
/// Never replace an identified field. A focus change, window/control
/// change or a different non-editable element ends the search.
#[cfg(windows)]
fn resolve_initial(mut first: Option<Focus>, unchanged: impl Fn() -> bool, mut read: impl FnMut() -> Option<Focus>) -> Option<Focus> {
    if !unchanged() { return Some(Focus::Interrupted); }
    if !matches!(first, None | Some(Focus::Pane(_))) { return first; }
    // The retry budget limits starting another read. A field already
    // returned under the watch must not become a window-only answer
    // just because the provider took longer than that budget.
    let next = retry_focus(
        &unchanged,
        || {
            let now = read()?;
            // A slow provider can go from no answer, to the host pane,
            // to its focused field. Keep the very first pane as the limit.
            if first.is_none() && matches!(now, Focus::Pane(_)) {
                first = Some(now);
                return None;
            }
            (first.as_ref() != Some(&now)).then_some(now)
        },
    );
    if !unchanged() { return Some(Focus::Interrupted); }
    if first.is_none() || matches!(next, Some(Focus::Element(_) | Focus::NativeEdit(_))) { next } else { first }
}

#[cfg(windows)]
fn focused_control(window: usize) -> Option<usize> {
    use windows::Win32::UI::WindowsAndMessaging::{GetGUIThreadInfo, GUITHREADINFO};
    let mut info = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    unsafe { GetGUIThreadInfo(0, &mut info).ok()? };
    // The top-level window alone isn't a field. A browser may only gain
    // a focused child after accessibility starts up.
    (info.hwndActive.0 as usize == window && !info.hwndFocus.0.is_null() && info.hwndFocus != info.hwndActive)
        .then_some(info.hwndFocus.0 as usize)
}

#[cfg(target_os = "macos")]
fn foreground() -> Option<usize> {
    // The AX window and focused element refine this process identity.
    crate::axmac::front().map(|f| f.pid as usize)
}

#[cfg(windows)]
fn foreground() -> Option<usize> {
    let hwnd = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
    (!hwnd.0.is_null()).then_some(hwnd.0 as usize)
}

#[cfg(target_os = "linux")]
fn foreground() -> Option<usize> {
    crate::x11::front().map(|f| f.window as usize)
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn foreground() -> Option<usize> {
    None
}

#[cfg(target_os = "macos")]
fn read_focus(window: usize, continuing: bool) -> Option<Focus> {
    crate::axmac::focus(window as i32, continuing)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn read_focus(_window: usize, _continuing: bool) -> Option<Focus> {
    None
}

#[cfg(windows)]
fn read_focus(_window: usize, continuing: bool) -> Option<Focus> {
    observe_focus(continuing).ok().flatten()
}

#[cfg(windows)]
fn observe_focus(continuing: bool) -> Result<Option<Focus>, std::sync::mpsc::RecvTimeoutError> {
    // UI Automation can block on another process. Only integer IDs cross
    // threads, never COM interfaces.
    let (send, recv) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = send.send(runtime_id(continuing));
    });
    recv.recv_timeout(Duration::from_millis(300))
}

#[cfg(windows)]
fn runtime_id(continuing: bool) -> Option<Focus> {
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, SAFEARRAY};
    use windows::Win32::System::Ole::{SafeArrayDestroy, SafeArrayGetDim, SafeArrayGetElement, SafeArrayGetElemsize, SafeArrayGetLBound, SafeArrayGetUBound};
    use windows::core::Interface;
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationTextPattern, TextPatternRangeEndpoint_End, TextPatternRangeEndpoint_Start,
        UIA_TextPatternId, UIA_ValuePatternId, UIA_EditControlTypeId, UIA_DocumentControlTypeId, UIA_PaneControlTypeId,
    };

    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) { unsafe { CoUninitialize() } }
    }
    struct IdArray(*mut SAFEARRAY);
    impl Drop for IdArray {
        fn drop(&mut self) { unsafe { let _ = SafeArrayDestroy(self.0); } }
    }

    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok()?;
        let _apartment = Apartment;
        let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
        let el = uia.GetFocusedElement().ok()?;
        if let Some(hwnd) = crate::context::win_edit::focused(&el) {
            if continuing {
                let (start, end) = crate::context::win_edit::selection(hwnd)?;
                if start != end { return Some(Focus::Selection); }
            }
            return Some(Focus::NativeEdit(hwnd.0 as usize));
        }
        if continuing {
            if let Ok(pattern) = el.GetCurrentPattern(UIA_TextPatternId) {
                let selection = pattern.cast::<IUIAutomationTextPattern>().ok()?.GetSelection().ok()?;
                match selection.Length().ok()? {
                    0 => return None, // no caret reported during a redraw
                    1 => {}
                    _ => return Some(Focus::Selection),
                }
                let range = selection.GetElement(0).ok()?;
                if range.CompareEndpoints(TextPatternRangeEndpoint_Start, &range, TextPatternRangeEndpoint_End).ok()? != 0 {
                    return Some(Focus::Selection);
                }
            }
        }
        let raw = el.GetRuntimeId().ok()?;
        if raw.is_null() { return None; }
        let array = IdArray(raw);
        if SafeArrayGetDim(array.0) != 1 || SafeArrayGetElemsize(array.0) != std::mem::size_of::<i32>() as u32 {
            return None;
        }
        let first = SafeArrayGetLBound(array.0, 1).ok()?;
        let last = SafeArrayGetUBound(array.0, 1).ok()?;
        if !(0..128).contains(&last.checked_sub(first)?) { return None; }
        let mut id = Vec::new();
        for index in first..=last {
            let mut part = 0i32;
            SafeArrayGetElement(array.0, &index, std::ptr::addr_of_mut!(part).cast()).ok()?;
            id.push(part);
        }
        let role = el.CurrentControlType().ok()?;
        #[cfg(test)]
        crate::diag::log(&format!("UIA test: control type {}", role.0));
        Some(if role == UIA_EditControlTypeId || role == UIA_DocumentControlTypeId {
            Focus::Element(id)
        } else if role == UIA_PaneControlTypeId
            && el.GetCurrentPattern(UIA_TextPatternId).is_err() && el.GetCurrentPattern(UIA_ValuePatternId).is_err()
        {
            Focus::Pane(id)
        } else {
            Focus::Other(id)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn a_late_first_paste_requires_an_editor_and_a_caret_check() {
        let edit = Focus::NativeEdit(7);
        assert_eq!(FirstPaste::late(Some(&edit), Some(7)), FirstPaste::CaretOnly);
        assert_eq!(FirstPaste::late(Some(&edit), None), FirstPaste::Stop);
        assert_eq!(FirstPaste::late(Some(&edit), Some(8)), FirstPaste::Stop);
        assert_eq!(FirstPaste::late(Some(&Focus::Element(vec![1])), None), FirstPaste::CaretOnly);
        for answer in [None, Some(Focus::Pane(vec![1])), Some(Focus::Other(vec![1])),
                       Some(Focus::Selection), Some(Focus::Interrupted)] {
            assert_eq!(FirstPaste::late(answer.as_ref(), Some(7)), FirstPaste::Stop);
        }
    }

    #[cfg(windows)]
    #[test]
    fn only_an_initial_missing_answer_or_noneditable_pane_can_resolve_to_a_field() {
        let pane = || Some(Focus::Pane(vec![123]));
        let field = || Some(Focus::Element(vec![456]));
        for initial in [None, pane()] {
            let mut reads = [pane(), None, field()].into_iter();
            assert_eq!(resolve_initial(initial, || true, || reads.next().unwrap()), field());
        }
        for original in [field as fn() -> Option<Focus>, || Some(Focus::NativeEdit(5)), || Some(Focus::Other(vec![789]))] {
            assert_eq!(resolve_initial(original(), || true, || panic!("retargeted")), original());
        }
        let mut reads = [Some(Focus::Pane(vec![99])), field()].into_iter();
        assert_eq!(resolve_initial(pane(), || true, || reads.next().unwrap()), pane());
        assert_eq!(reads.next(), Some(field()));
    }

    #[cfg(windows)]
    #[test]
    fn a_slow_answer_under_the_focus_watch_keeps_its_identity() {
        let field = resolve_initial(None, || true, || {
            std::thread::sleep(Duration::from_millis(570));
            Some(Focus::Element(vec![456]))
        });
        assert_eq!(field, Some(Focus::Element(vec![456])));
    }

    #[cfg(windows)]
    #[test]
    fn interrupted_capture_cannot_authorize_a_late_field_or_window_only_paste() {
        for first in [None, Some(Focus::Pane(vec![1])), Some(Focus::Element(vec![2]))] {
            assert_eq!(resolve_initial(first, || false, || panic!("retargeted")), Some(Focus::Interrupted));
        }
        for first in [None, Some(Focus::Pane(vec![1]))] {
            let still = std::cell::Cell::new(true);
            assert_eq!(resolve_initial(first, || still.get(), || {
                still.set(false);
                Some(Focus::Element(vec![2]))
            }), Some(Focus::Interrupted));
        }
    }

    #[test]
    fn a_busy_provider_can_miss_several_checks_in_the_same_window() {
        let mut reads = [None, None, Some(7)].into_iter();
        assert_eq!(retry_focus(|| true, || reads.next().unwrap()), Some(7));
        let mut reads = [None, Some(8), Some(7)].into_iter();
        assert_eq!(retry_missing(&[0, 0], || true, || reads.next().unwrap()), Some(8));
        assert_eq!(reads.next(), Some(Some(7)));
    }

    #[test]
    fn an_unanswered_query_and_a_field_without_accessibility_are_distinct() {
        let mut reads = [None, Some(None), Some(Some(7))].into_iter();
        assert_eq!(retry_missing(&[0, 0], || true, || reads.next().unwrap()), Some(None));
        assert_eq!(reads.next(), Some(Some(Some(7))));
        let mut attempts = 0;
        assert_eq!(retry_missing(&[0, 0], || true, || { attempts += 1; None::<i32> }), None);
        assert_eq!(attempts, 3);
    }

    #[test]
    fn stop_if_the_window_changes_during_a_wait_or_a_read() {
        assert_eq!(retry_focus(|| false, || Some(7)), None);
        let mut checks = [true, false].into_iter();
        let mut reads = [None, Some(7)].into_iter();
        assert_eq!(retry_missing(&[0], || checks.next().unwrap(), || reads.next().unwrap()), None);
        assert_eq!(reads.next(), Some(Some(7)));
        let here = std::cell::Cell::new(true);
        let mut reads = [None, Some(7)].into_iter();
        assert_eq!(retry_missing(&[0], || here.get(), || {
            let value = reads.next().unwrap();
            if value.is_some() { here.set(false); }
            value
        }), None);
    }

    #[test]
    fn two_fields_in_one_window_are_not_interchangeable() {
        let editor = [42, 1];
        let search = [42, 2];
        assert!(known_match(Some(&editor), Some(&editor)));
        assert!(!known_match(Some(&editor), Some(&search)));
        assert!(!known_match(Some(&editor), None));
        assert!(!known_match::<[i32; 2]>(None, None));
    }
}
