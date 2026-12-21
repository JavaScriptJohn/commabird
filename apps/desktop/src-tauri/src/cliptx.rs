//! Paste with the user's clipboard put back only after the app has read the
//! dictation. The old way restored it after a fixed 450 ms, and an app that
//! was busy (or slow, like many Electron apps) then pasted the user's old
//! clipboard instead of what they said.
//!
//! The dictation goes on the clipboard as a promise: the system asks CommaBird
//! for the text when an app reads it (Windows delayed rendering, WM_RENDERFORMAT;
//! a Mac NSPasteboardItemDataProvider; on Linux CommaBird owns the X selection
//! and answers each request itself, see x11clip.rs). Reads after the paste keystroke are
//! the receipt. Once they stop for a moment, the user's clipboard goes back,
//! unless something else has taken the clipboard since (the user copied
//! something: theirs wins). Idea from Handy's "reliable paste" (MIT).
//!
//! A restore that is still waiting when the next piece of a dictation is
//! pasted hands its saved clipboard on to that paste, so live typing puts
//! the user's clipboard back once, after the last piece.

use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

/// Quiet after the last read before restoring: some apps read twice
/// (Chromium checks the formats, then reads).
const QUIET: Duration = Duration::from_millis(200);
/// Restore anyway after this long without a read.
const TIMEOUT: Duration = Duration::from_secs(5);

/// Preparing the clipboard isn't a paste. A skipped shortcut can be tried
/// at key-up. If even part of the shortcut may have gone out, don't retry it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dispatch {
    Skipped,
    #[cfg_attr(not(any(windows, target_os = "linux", test)), allow(dead_code))]
    Incomplete,
    Sent,
}

enum Failure {
    Unconfirmed,
    ClipboardTaken,
}

/// Shared only by the pastes of one recording. A promise waiting for a
/// read, or one that timed out, cannot authorize undo. A read by itself
/// still isn't proof of insertion (the field and suffix must also match).
#[derive(Default)]
pub struct Receipt {
    pending: AtomicUsize,
    confirmed: AtomicBool,
    failure: OnceLock<Failure>,
    pub entry_id: OnceLock<String>,
}

impl Receipt {
    fn begin(&self) {
        self.pending.fetch_add(1, Ordering::SeqCst);
    }

    fn finish(&self, read: bool) {
        if read {
            self.confirmed.store(true, Ordering::SeqCst);
        } else {
            let _ = self.failure.set(Failure::Unconfirmed);
        }
        self.pending.fetch_sub(1, Ordering::SeqCst);
    }

    /// If a copy interrupted the paste, even the error path must leave
    /// that new clipboard alone. The transcript is still in History.
    pub fn clipboard_taken(&self) -> bool {
        matches!(self.failure.get(), Some(Failure::ClipboardTaken))
    }

    pub fn allows_undo(&self) -> bool {
        self.pending.load(Ordering::SeqCst) == 0 && self.confirmed.load(Ordering::SeqCst) && self.failure.get().is_none()
    }

    /// Without a read receipt, a dispatched shortcut can never be safely
    /// replayed or undone. A skipped shortcut changes nothing.
    pub fn without_receipt(&self, dispatch: Dispatch) {
        if dispatch != Dispatch::Skipped {
            let _ = self.failure.set(Failure::Unconfirmed);
        }
    }

    /// Do not replace a live piece on the clipboard or in the field while
    /// the editor is still waiting to read it. A read during the quiet
    /// period suffices, so a responsive app incurs no extra delay.
    pub fn ready_for_next(&self) -> bool {
        self.wait_for_read(Duration::from_millis(350))
    }

    /// A slow editor can pause live typing. At key-up, give its outstanding
    /// paste the rest of its normal read deadline before deciding what landed.
    pub fn ready_for_final(&self) -> bool {
        self.wait_for_read(TIMEOUT)
    }

    fn wait_for_read(&self, limit: Duration) -> bool {
        let start = Instant::now();
        loop {
            let pending = self.pending.load(Ordering::SeqCst);
            if self.failure.get().is_some() {
                return false;
            }
            if pending == 0 || PENDING.lock().as_ref().is_some_and(|p| {
                std::ptr::eq(p.receipt.as_ref(), self) && p.read()
            }) {
                return true;
            }
            if start.elapsed() >= limit {
                return self.allows_undo();
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

struct Pending {
    receipt: Arc<Receipt>,
    reads_before: u64,
    /// Plain text to leave after the paste. This is the original clipboard
    /// when restoring it, or the dictation itself when restoration is off.
    leave: String,
    /// Set when a newer paste (or a copy) took over this restore.
    taken: AtomicBool,
}

impl Pending {
    fn read(&self) -> bool {
        platform::reads() > self.reads_before
    }
}

// A timeout may copy the whole dictation through paste::copy on this
// same thread. No other transfer can take over between the ownership
// check and that copy.
pub static TRANSFER: parking_lot::ReentrantMutex<()> = parking_lot::ReentrantMutex::new(());

static PENDING: Mutex<Option<Arc<Pending>>> = Mutex::new(None);

/// Asked (on a background thread) when a paste was sent but no app read it:
/// the cursor wasn't in anything that takes text, so the words went nowhere.
/// Returning true keeps the dictation on the clipboard instead of putting
/// the user's old clipboard back (the caller says so on screen).
type OnMissed = fn(&Receipt) -> bool;
static ON_MISSED: Mutex<Option<OnMissed>> = Mutex::new(None);

pub fn on_missed(f: OnMissed) {
    *ON_MISSED.lock() = Some(f);
}

/// Whether this system can publish a promise (else paste.rs uses the old way).
pub fn supported() -> bool {
    #[cfg(target_os = "linux")]
    let ok = crate::x11clip::supported();
    #[cfg(not(target_os = "linux"))]
    let ok = cfg!(any(windows, target_os = "macos"));
    ok
}

/// Takes over a restore that is still waiting: it won't run, and its saved
/// clipboard is returned while the clipboard still holds the dictation (if
/// the user copied something since, that is theirs now: `None`).
pub fn take_pending() -> Option<String> {
    let p = PENDING.lock().take()?;
    p.taken.store(true, Ordering::SeqCst);
    let ours = platform::still_ours();
    let read = p.read();
    if !ours && !read {
        let _ = p.receipt.failure.set(Failure::ClipboardTaken);
    }
    p.receipt.finish(read);
    ours.then(|| p.leave.clone())
}

/// Puts a waiting restore through now (before CommaBird itself uses the clipboard
/// for something else, like copying the selection), if the dictation is
/// still on the clipboard.
pub fn settle_now() {
    if let Some(prev) = take_pending() {
        restore_if_owned(&prev);
    }
}

pub fn restore_if_owned(previous: &str) {
    if platform::still_ours() {
        platform::restore(previous);
    }
}

/// A user copy during the last focus check must never be pasted as a draft.
pub fn owns_promise() -> bool {
    platform::still_ours()
}

/// Publishes `text` as a promise, runs `send`, then leaves `leave` as plain text once the
/// app has read it. Returns `send`'s result, or `None` if the promise could
/// not be published (nothing was changed; use the old way).
pub fn paste(text: &str, leave: String, receipt: &Arc<Receipt>, send: impl FnOnce() -> Dispatch) -> Option<Dispatch> {
    if !platform::publish(text) {
        return None;
    }
    let reads_before = platform::reads();
    let dispatch = send();
    if dispatch != Dispatch::Sent {
        if platform::still_ours() {
            receipt.without_receipt(dispatch);
            platform::restore(&leave);
        } else {
            let _ = receipt.failure.set(Failure::ClipboardTaken);
        }
        return Some(dispatch);
    }
    receipt.begin();
    let pending = Arc::new(Pending { leave, taken: AtomicBool::new(false), receipt: receipt.clone(), reads_before });
    *PENDING.lock() = Some(pending.clone());
    std::thread::spawn(move || wait_and_restore(pending));
    Some(dispatch)
}

fn wait_and_restore(pending: Arc<Pending>) {
    let start = Instant::now();
    let mut seen = pending.reads_before;
    let mut last_read: Option<Instant> = None;
    let outcome = loop {
        std::thread::sleep(Duration::from_millis(20));
        if pending.taken.load(Ordering::SeqCst) {
            return;
        }
        if !platform::still_ours() {
            break "the clipboard changed meanwhile, left as it is";
        }
        let r = platform::reads();
        if r > seen {
            seen = r;
            last_read = Some(Instant::now());
        }
        if last_read.is_some_and(|t| t.elapsed() >= QUIET) {
            break "read by the app";
        }
        if start.elapsed() >= TIMEOUT {
            break "no read in time";
        }
    };
    let _transfer = TRANSFER.lock();
    let mut slot = PENDING.lock();
    if !slot.as_ref().is_some_and(|p| Arc::ptr_eq(p, &pending)) {
        return;
    }
    *slot = None;
    // A read can arrive while waiting for TRANSFER at the deadline.
    let read = last_read.is_some() || pending.read();
    if !read {
        if !platform::still_ours() {
            let _ = pending.receipt.failure.set(Failure::ClipboardTaken);
        }
        pending.receipt.finish(false);
    }
    if !read && outcome == "no read in time" && platform::still_ours() {
        let hook = *ON_MISSED.lock();
        drop(slot);
        if hook.is_some_and(|f| f(&pending.receipt)) {
            crate::diag::log(&format!("clipboard: no app read the paste in {} ms, the dictation stays on the clipboard", start.elapsed().as_millis()));
            return;
        }
        slot = PENDING.lock();
        if slot.is_some() {
            // A newer paste took over meanwhile: it restores.
            return;
        }
    }
    let restored = platform::still_ours() && platform::restore(&pending.leave);
    // A successful read only settles once the owner thread has finished
    // putting the clipboard back. An intervening copy still wins.
    if read {
        pending.receipt.finish(true);
    }
    drop(slot);
    crate::diag::log(&format!(
        "clipboard: {outcome} after {} ms, {}",
        start.elapsed().as_millis(),
        if restored { "restored" } else { "not restored" }
    ));
}

#[cfg(target_os = "macos")]
mod platform {
    use std::ffi::CString;
    use std::sync::atomic::{AtomicIsize, Ordering};

    extern "C" {
        fn commabird_pb_publish(text: *const std::os::raw::c_char) -> isize;
        fn commabird_pb_reads() -> isize;
        fn commabird_pb_change_count() -> isize;
    }

    /// The pasteboard's change count right after our last publish.
    static OURS: AtomicIsize = AtomicIsize::new(-1);

    pub fn publish(text: &str) -> bool {
        let Ok(c) = CString::new(text.replace('\0', "")) else { return false };
        let n = unsafe { commabird_pb_publish(c.as_ptr()) };
        OURS.store(n, Ordering::SeqCst);
        n >= 0
    }

    pub fn reads() -> u64 {
        unsafe { commabird_pb_reads() }.max(0) as u64
    }

    pub fn still_ours() -> bool {
        let ours = OURS.load(Ordering::SeqCst);
        ours >= 0 && unsafe { commabird_pb_change_count() } == ours
    }

    pub fn restore(text: &str) -> bool {
        OURS.store(-1, Ordering::SeqCst);
        arboard::Clipboard::new().and_then(|mut cb| cb.set_text(text.to_string())).is_ok()
    }
}

#[cfg(windows)]
mod platform {
    //! A hidden message-only window on its own thread owns the clipboard
    //! while a dictation is on it, so Windows can send it WM_RENDERFORMAT.
    //! Every clipboard call runs on that thread (SendMessage).

    use parking_lot::Mutex;
    use std::sync::OnceLock;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{GlobalFree, HANDLE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardOwner, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    use windows::Win32::System::Ole::CF_UNICODETEXT;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, RegisterClassW, SendMessageW, HWND_MESSAGE, MSG,
        WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_DESTROYCLIPBOARD, WM_RENDERALLFORMATS, WM_RENDERFORMAT, WNDCLASSW,
    };

    const WM_PUBLISH: u32 = WM_APP + 1;
    const WM_RESTORE: u32 = WM_APP + 2;

    struct Owner {
        /// The promised text, UTF-16 with its terminating zero.
        text: Vec<u16>,
        reads: u64,
        /// Someone else emptied the clipboard since we published.
        lost: bool,
        /// The next publish or restore. The old promise must keep serving
        /// its own text until the owner thread has the clipboard open.
        staged: Vec<u16>,
    }

    static OWNER: Mutex<Owner> = Mutex::new(Owner { text: Vec::new(), reads: 0, lost: true, staged: Vec::new() });
    static WINDOW: OnceLock<Option<isize>> = OnceLock::new();

    fn hwnd() -> Option<HWND> {
        let h = WINDOW.get_or_init(|| {
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || unsafe {
                let Ok(module) = GetModuleHandleW(PCWSTR::null()) else {
                    let _ = tx.send(None);
                    return;
                };
                let class = w!("CommaBirdClipboardOwner");
                let wc = WNDCLASSW { lpfnWndProc: Some(proc_), hInstance: module.into(), lpszClassName: class, ..Default::default() };
                RegisterClassW(&wc);
                let made = CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    class,
                    w!("CommaBird clipboard"),
                    WINDOW_STYLE::default(),
                    0,
                    0,
                    0,
                    0,
                    Some(HWND_MESSAGE),
                    None,
                    Some(module.into()),
                    None,
                );
                let Ok(hwnd) = made else {
                    let _ = tx.send(None);
                    return;
                };
                let _ = tx.send(Some(hwnd.0 as isize));
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    DispatchMessageW(&msg);
                }
            });
            rx.recv().ok().flatten()
        });
        h.map(|h| HWND(h as *mut _))
    }

    /// Puts UTF-16 text (with its zero) on the open clipboard.
    unsafe fn set_unicode(text: &[u16]) -> bool {
        let Ok(hg) = GlobalAlloc(GMEM_MOVEABLE, text.len() * 2) else { return false };
        let p = GlobalLock(hg) as *mut u16;
        if p.is_null() {
            let _ = GlobalFree(Some(hg));
            return false;
        }
        std::ptr::copy_nonoverlapping(text.as_ptr(), p, text.len());
        let _ = GlobalUnlock(hg);
        if SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(hg.0))).is_err() {
            let _ = GlobalFree(Some(hg));
            return false;
        }
        true
    }

    /// Keeps what CommaBird puts on the clipboard out of Win+V history, the
    /// cloud clipboard and clipboard monitors (which would also read the
    /// promise early).
    unsafe fn mark_private() {
        for (name, value) in [
            (w!("ExcludeClipboardContentFromMonitorProcessing"), 1u32),
            (w!("CanIncludeInClipboardHistory"), 0),
            (w!("CanUploadToCloudClipboard"), 0),
        ] {
            let format = RegisterClipboardFormatW(name);
            if format == 0 {
                continue;
            }
            let Ok(hg) = GlobalAlloc(GMEM_MOVEABLE, 4) else { continue };
            let p = GlobalLock(hg) as *mut u32;
            if p.is_null() {
                let _ = GlobalFree(Some(hg));
                continue;
            }
            *p = value;
            let _ = GlobalUnlock(hg);
            if SetClipboardData(format, Some(HANDLE(hg.0))).is_err() {
                let _ = GlobalFree(Some(hg));
            }
        }
    }

    /// Opens the clipboard for `hwnd`, retrying briefly while another app
    /// has it open.
    unsafe fn open(hwnd: HWND) -> bool {
        for _ in 0..10 {
            if OpenClipboard(Some(hwnd)).is_ok() {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        false
    }

    unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        match msg {
            WM_RENDERFORMAT => {
                if wp.0 as u32 == CF_UNICODETEXT.0 as u32 {
                    let text = OWNER.lock().text.clone();
                    if set_unicode(&text) {
                        OWNER.lock().reads += 1;
                    }
                }
                LRESULT(0)
            }
            WM_RENDERALLFORMATS => {
                // The window is going away with the promise unread: fill it in.
                if open(hwnd) {
                    if GetClipboardOwner().is_ok_and(|o| o == hwnd) {
                        let text = OWNER.lock().text.clone();
                        set_unicode(&text);
                    }
                    let _ = CloseClipboard();
                }
                LRESULT(0)
            }
            WM_DESTROYCLIPBOARD => {
                OWNER.lock().lost = true;
                LRESULT(0)
            }
            WM_PUBLISH => {
                if !open(hwnd) {
                    return LRESULT(0);
                }
                let ok = EmptyClipboard().is_ok() && {
                    {
                        let mut owner = OWNER.lock();
                        owner.text = std::mem::take(&mut owner.staged);
                        owner.reads = 0;
                    }
                    mark_private();
                    // No data yet: Windows asks for it when an app reads.
                    let _ = SetClipboardData(CF_UNICODETEXT.0 as u32, None);
                    true
                };
                let _ = CloseClipboard();
                OWNER.lock().lost = !ok;
                LRESULT(ok as isize)
            }
            WM_RESTORE => {
                if !open(hwnd) {
                    return LRESULT(0);
                }
                let text = std::mem::take(&mut OWNER.lock().staged);
                // Another app can take ownership during the wait to open.
                let ours = GetClipboardOwner().is_ok_and(|o| o == hwnd) && !OWNER.lock().lost;
                let ok = ours && EmptyClipboard().is_ok() && {
                    mark_private();
                    set_unicode(&text)
                };
                let _ = CloseClipboard();
                LRESULT(ok as isize)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }

    pub fn publish(text: &str) -> bool {
        let Some(h) = hwnd() else { return false };
        OWNER.lock().staged = text.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe { SendMessageW(h, WM_PUBLISH, None, None) }.0 != 0
    }

    pub fn reads() -> u64 {
        OWNER.lock().reads
    }

    pub fn still_ours() -> bool {
        let Some(h) = hwnd() else { return false };
        !OWNER.lock().lost && unsafe { GetClipboardOwner() }.is_ok_and(|o| o == h)
    }

    pub fn restore(text: &str) -> bool {
        let Some(h) = hwnd() else { return false };
        OWNER.lock().staged = text.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe { SendMessageW(h, WM_RESTORE, None, None) }.0 != 0
    }
}

#[cfg(target_os = "linux")]
mod platform {
    pub fn publish(text: &str) -> bool {
        crate::x11clip::set(text, true)
    }
    pub fn reads() -> u64 {
        crate::x11clip::reads()
    }
    pub fn still_ours() -> bool {
        crate::x11clip::holds_dictation()
    }
    pub fn restore(text: &str) -> bool {
        crate::x11clip::set(text, false)
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
mod platform {
    pub fn publish(_text: &str) -> bool {
        false
    }
    pub fn reads() -> u64 {
        0
    }
    pub fn still_ours() -> bool {
        false
    }
    pub fn restore(_text: &str) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unsent_draft_does_not_block_the_final_paste_or_authorize_undo() {
        let r = Receipt::default();
        r.without_receipt(Dispatch::Skipped);
        assert!(r.ready_for_next());
        assert!(!r.allows_undo());
        r.begin();
        r.finish(true);
        assert!(r.ready_for_final());
        assert!(r.allows_undo());
        r.without_receipt(Dispatch::Skipped);
        assert!(r.ready_for_final());
        assert!(r.allows_undo());
    }

    #[test]
    fn a_partial_shortcut_does_not_authorize_replay() {
        let r = Receipt::default();
        r.without_receipt(Dispatch::Incomplete);
        assert!(!r.ready_for_final());
        assert!(!r.allows_undo());
    }

    #[test]
    fn a_plain_clipboard_write_is_never_an_edit_receipt() {
        let direct = Receipt::default();
        direct.without_receipt(Dispatch::Sent);
        assert!(!direct.allows_undo());
        assert!(!direct.ready_for_next());
    }

    #[test]
    fn a_late_miss_invalidates_only_its_own_recording() {
        let old = Receipt::default();
        old.begin();
        assert!(!old.allows_undo());
        let next = Receipt::default();
        next.begin();
        next.finish(true);
        old.finish(false);
        assert!(!old.allows_undo());
        assert!(!old.ready_for_next());
        assert!(next.allows_undo());
        assert!(next.ready_for_next());
        // A later successful piece can't turn a partial paste into a whole one.
        old.begin();
        old.finish(true);
        assert!(!old.allows_undo());
    }
}
