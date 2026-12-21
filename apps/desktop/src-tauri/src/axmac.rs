//! macOS Accessibility: which app is in front, and the text before the cursor
//! in its focused field.
//!
//! Electron apps (Claude, Slack, VS Code, Discord) and Chromium browsers
//! (Chrome, Edge, Brave, Arc) build their accessibility tree only once an
//! assistive app asks for it. Until then their text boxes show no text and no
//! cursor, so every read came back empty. The first time a read in such an
//! app finds nothing, CommaBird asks for the tree and reads again: Electron takes
//! AXManualAccessibility (which, unlike AXEnhancedUserInterface, doesn't
//! change how other tools move its windows); Chromium browsers only take
//! AXEnhancedUserInterface, and build the tree two seconds later, so in a
//! browser the first dictation after it starts can't read the page yet.

use core_foundation::base::{CFEqual, CFRelease, CFTypeRef, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::string::{CFString, CFStringRef};
use std::collections::HashSet;
use std::sync::Mutex;
use std::ffi::c_void;
use std::time::Duration;

type Element = *const c_void;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct CFRange {
    location: isize,
    length: isize,
}

const AX_VALUE_CFRANGE: u32 = 4;
const AX_NO_VALUE: i32 = -25212;

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXUIElementCreateApplication(pid: i32) -> Element;
    fn AXUIElementCreateSystemWide() -> Element;
    fn AXUIElementCopyAttributeValue(el: Element, attr: CFStringRef, value: *mut CFTypeRef) -> i32;
    fn AXUIElementCopyParameterizedAttributeValue(
        el: Element,
        attr: CFStringRef,
        param: CFTypeRef,
        value: *mut CFTypeRef,
    ) -> i32;
    fn AXUIElementSetAttributeValue(el: Element, attr: CFStringRef, value: CFTypeRef) -> i32;
    fn AXUIElementSetMessagingTimeout(el: Element, seconds: f32) -> i32;
    fn AXValueCreate(kind: u32, value: *const c_void) -> CFTypeRef;
    fn AXValueGetValue(value: CFTypeRef, kind: u32, out: *mut c_void) -> bool;
    fn AXValueGetTypeID() -> usize;
    fn CFGetTypeID(cf: CFTypeRef) -> usize;
    fn CFStringGetTypeID() -> usize;
}

/// A CF object we own, released when dropped.
struct Owned(CFTypeRef);

impl Owned {
    fn new(r: CFTypeRef) -> Option<Owned> {
        (!r.is_null()).then_some(Owned(r))
    }
    fn el(&self) -> Element {
        self.0 as Element
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) }
    }
}

unsafe fn attr(el: Element, name: &str) -> Result<Owned, i32> {
    let key = CFString::new(name);
    let mut out: CFTypeRef = std::ptr::null();
    let err = AXUIElementCopyAttributeValue(el, key.as_concrete_TypeRef(), &mut out);
    if err != 0 {
        if !out.is_null() {
            CFRelease(out);
        }
        return Err(err);
    }
    Owned::new(out).ok_or(AX_NO_VALUE)
}

unsafe fn string_of(o: &Owned) -> Option<String> {
    (CFGetTypeID(o.0) == CFStringGetTypeID()).then(|| CFString::wrap_under_get_rule(o.0 as CFStringRef).to_string())
}

unsafe fn range_of(o: &Owned) -> Option<CFRange> {
    if CFGetTypeID(o.0) != AXValueGetTypeID() {
        return None;
    }
    let mut r = CFRange::default();
    AXValueGetValue(o.0, AX_VALUE_CFRANGE, &mut r as *mut CFRange as *mut c_void).then_some(r)
}

unsafe fn text_attr(el: Element, name: &str) -> Option<String> {
    attr(el, name).ok().and_then(|o| string_of(&o))
}

/// The app in front, from the window server's own record (not the
/// Accessibility API, which an app can leave unanswered).
pub struct Front {
    pub pid: i32,
    pub id: String,
    pub name: String,
}

pub fn front() -> Option<Front> {
    use objc2_app_kit::NSWorkspace;
    objc2::rc::autoreleasepool(|_| {
        let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
        Some(Front {
            pid: app.processIdentifier(),
            id: app.bundleIdentifier().map(|s| s.to_string()).unwrap_or_default(),
            name: app.localizedName().map(|s| s.to_string()).unwrap_or_default(),
        })
    })
}

/// Retain the actual accessibility elements, never the field's contents or
/// a title. Two text boxes in the same process can have identical labels.
pub struct Focus {
    window: Option<Owned>,
    field: Option<Owned>,
}

// SAFETY: These are retained, immutable AXUIElement references. Only
// CFEqual and CFRelease touch them after construction. No AppKit or
// mutable CF objects are shared between threads.
unsafe impl Send for Focus {}
unsafe impl Sync for Focus {}

impl Focus {
    pub fn has_field(&self) -> bool {
        self.field.is_some()
    }

    /// Whether an ordinary insert meant for this starting focus may go to
    /// `now`: see `insert_fits`.
    pub fn admits_insert(&self, now: &Focus) -> bool {
        insert_fits(
            (self.window.as_ref(), self.field.as_ref()),
            (now.window.as_ref(), now.field.as_ref()),
            |a, b| unsafe { CFEqual(a.0, b.0) != 0 },
        )
    }
}

/// Whether an ordinary insert meant for the starting (window, field) may go
/// to the current one. An Electron app names its window but no focused
/// element until its accessibility tree is built, and CommaBird's own first
/// screen read asks it to build one, so its field can appear by key-up.
/// With no field known at the start, the same window is required, as the
/// same app is for an app with no accessibility at all. A known field must
/// stay the same field. Erasing always needs a known field (`has_field`).
fn insert_fits<T>(start: (Option<&T>, Option<&T>), now: (Option<&T>, Option<&T>), same: impl Fn(&T, &T) -> bool) -> bool {
    let both = |a: Option<&T>, b: Option<&T>| match (a, b) {
        (Some(a), Some(b)) => same(a, b),
        (None, None) => true,
        _ => false,
    };
    match start {
        (Some(window), None) => now.0.is_some_and(|now| same(window, now)),
        (window, field) => both(window, now.0) && both(field, now.1),
    }
}

impl PartialEq for Focus {
    fn eq(&self, other: &Self) -> bool {
        let same = |a: &Option<Owned>, b: &Option<Owned>| match (a, b) {
            (Some(x), Some(y)) => unsafe { CFEqual(x.0, y.0) != 0 },
            (None, None) => true,
            _ => false,
        };
        same(&self.window, &other.window) && same(&self.field, &other.field)
    }
}

unsafe fn multiple_ranges(el: Element) -> bool {
    use core_foundation::array::{CFArrayGetCount, CFArrayGetTypeID};
    attr(el, "AXSelectedTextRanges").is_ok_and(|a| {
        CFGetTypeID(a.0) == CFArrayGetTypeID() && CFArrayGetCount(a.0.cast()) > 1
    })
}

pub fn focus(pid: i32, continuing: bool) -> Option<Focus> {
    unsafe {
        let app = Owned::new(AXUIElementCreateApplication(pid))?;
        AXUIElementSetMessagingTimeout(app.el(), 0.15);
        let window = attr(app.el(), "AXFocusedWindow").ok();
        let field = attr(app.el(), "AXFocusedUIElement").ok();
        if let Some(f) = field.as_ref().filter(|_| continuing) {
            AXUIElementSetMessagingTimeout(f.el(), 0.15);
            let selection = attr(f.el(), "AXSelectedTextRange").ok().and_then(|v| range_of(&v));
            if selection.is_some_and(|s| s.length != 0 || s.location < 0) || multiple_ranges(f.el()) {
                return None;
            }
        }
        (window.is_some() || field.is_some()).then_some(Focus { window, field })
    }
}

/// Why a read found nothing, and whether asking the app for its
/// accessibility tree could change that.
struct Miss {
    why: String,
    wake: bool,
}

impl Miss {
    fn wake(why: String) -> Miss {
        Miss { why, wake: true }
    }
}

/// Apps already asked for their accessibility tree (by process id).
static WOKEN: Mutex<Option<HashSet<i32>>> = Mutex::new(None);

/// Asks an Electron app or Chromium browser to build its accessibility tree.
/// Only the first time per process: true when it was asked just now.
unsafe fn wake(pid: i32, bundle_id: &str, app: Element) -> bool {
    let fresh = WOKEN.lock().map(|mut w| w.get_or_insert_with(HashSet::new).insert(pid)).unwrap_or(false);
    if fresh {
        // Older Electron versions report an error even when this worked, so
        // the result isn't checked: the read after it tells.
        let on = CFBoolean::true_value();
        let key = CFString::new("AXManualAccessibility");
        AXUIElementSetAttributeValue(app, key.as_concrete_TypeRef(), on.as_CFTypeRef());
        if chromium_browser(bundle_id) {
            let key = CFString::new("AXEnhancedUserInterface");
            AXUIElementSetAttributeValue(app, key.as_concrete_TypeRef(), on.as_CFTypeRef());
        }
    }
    fresh
}

/// Browsers built on Chromium, which ignore AXManualAccessibility.
pub fn chromium_browser(bundle_id: &str) -> bool {
    let id = bundle_id.to_lowercase();
    [
        "com.google.chrome",
        "org.chromium.",
        "com.microsoft.edgemac",
        "com.brave.browser",
        "company.thebrowser.",
        "com.vivaldi.vivaldi",
        "com.operasoftware.opera",
    ]
    .iter()
    .any(|p| id.starts_with(p))
}

/// Up to `look_back` characters (UTF-16 units) before the cursor in the
/// focused field of the app in front, and whether the app said where the
/// cursor is. `Err` says why nothing was read: element roles and error codes
/// only, never text, so it can go in the decision log.
pub fn before_cursor(look_back: usize) -> Result<(String, bool), String> {
    let Some(Front { pid, id, .. }) = front() else {
        return system_wide(look_back);
    };
    unsafe {
        let app = Owned::new(AXUIElementCreateApplication(pid) as CFTypeRef).ok_or("no app element")?;
        // A hung app shouldn't hold the read for the default six seconds.
        AXUIElementSetMessagingTimeout(app.el(), 0.4);
        let miss = match read_focused(app.el(), look_back) {
            Ok(read) => return Ok(read),
            Err(miss) => miss,
        };
        if !miss.wake || !wake(pid, &id, app.el()) {
            return Err(miss.why);
        }
        // The tree is built in the background: give it a moment.
        let mut why = miss.why;
        for wait in [60, 120, 200] {
            std::thread::sleep(Duration::from_millis(wait));
            match read_focused(app.el(), look_back) {
                Ok(read) => return Ok(read),
                Err(m) => why = m.why,
            }
        }
        Err(format!("{why}, also after asking for its accessibility tree"))
    }
}

/// The same read through the system-wide element, for when the app in front
/// isn't known.
fn system_wide(look_back: usize) -> Result<(String, bool), String> {
    unsafe {
        let system = Owned::new(AXUIElementCreateSystemWide() as CFTypeRef).ok_or("no system element")?;
        AXUIElementSetMessagingTimeout(system.el(), 0.4);
        read_focused(system.el(), look_back).map_err(|m| m.why)
    }
}

unsafe fn read_focused(container: Element, look_back: usize) -> Result<(String, bool), Miss> {
    let focused = attr(container, "AXFocusedUIElement").map_err(|e| Miss::wake(format!("no focused element (AX error {e})")))?;
    let el = focused.el();
    let role = text_attr(el, "AXRole").unwrap_or_else(|| "unknown role".into());
    let subrole = text_attr(el, "AXSubrole").unwrap_or_default();
    if role == "AXSecureTextField" || subrole == "AXSecureTextField" {
        return Err(Miss { why: "password field: not read".into(), wake: false });
    }
    let cursor = attr(el, "AXSelectedTextRange").ok().and_then(|o| range_of(&o));
    let value = text_attr(el, "AXValue");
    let placeholder = text_attr(el, "AXPlaceholderValue");
    // Some apps report an empty field's grey hint text as its value.
    let value = match (value, placeholder) {
        (Some(t), Some(p)) if !p.trim().is_empty() && t.trim() == p.trim() => Some(String::new()),
        (t, _) => t,
    };
    match (value, cursor) {
        (Some(text), cursor) => {
            // AX ranges count UTF-16 units.
            let utf16: Vec<u16> = text.encode_utf16().collect();
            let end = cursor.map(|c| c.location.max(0) as usize).unwrap_or(utf16.len()).min(utf16.len());
            let start = end.saturating_sub(look_back);
            // A selection consumes the first Backspace. A clamped, invalid
            // range is also unsafe for replacing anything.
            let caret = cursor.is_some_and(|c| c.length == 0 && c.location == end as isize) && !multiple_ranges(el);
            Ok((String::from_utf16_lossy(&utf16[start..end]), caret))
        }
        (None, Some(c)) => {
            // Some fields say where the cursor is but not their whole text:
            // ask for just the piece before the cursor.
            let end = c.location.max(0);
            let start = (end - look_back as isize).max(0);
            let piece = CFRange { location: start, length: end - start };
            let param = Owned::new(AXValueCreate(AX_VALUE_CFRANGE, &piece as *const CFRange as *const c_void));
            let key = CFString::new("AXStringForRange");
            let mut out: CFTypeRef = std::ptr::null();
            let err = match &param {
                Some(p) => AXUIElementCopyParameterizedAttributeValue(el, key.as_concrete_TypeRef(), p.0, &mut out),
                None => AX_NO_VALUE,
            };
            match Owned::new(out) {
                Some(o) if err == 0 => match string_of(&o) {
                    Some(s) => {
                        let caret = c.length == 0 && c.location >= 0 && s.encode_utf16().count() == piece.length as usize && !multiple_ranges(el);
                        Ok((s, caret))
                    }
                    None => Err(Miss::wake(format!("{role} gives the cursor but no text"))),
                },
                _ => Err(Miss::wake(format!("{role} gives the cursor but no text (AX error {err})"))),
            }
        }
        (None, None) => Err(Miss::wake(format!("{role} has no text or cursor"))),
    }
}

#[cfg(test)]
mod tests {
    use super::insert_fits;

    #[test]
    fn a_field_that_appears_after_the_start_takes_an_insert_only_in_the_same_window() {
        let fits = |start: (Option<i32>, Option<i32>), now: (Option<i32>, Option<i32>)| {
            insert_fits((start.0.as_ref(), start.1.as_ref()), (now.0.as_ref(), now.1.as_ref()), |a, b| a == b)
        };
        // No field at the start (an Electron app before its tree is built).
        assert!(fits((Some(1), None), (Some(1), Some(7))));
        assert!(fits((Some(1), None), (Some(1), None)));
        assert!(!fits((Some(1), None), (Some(2), Some(7))));
        assert!(!fits((Some(1), None), (None, Some(7))));
        // A field known at the start must stay that field.
        assert!(fits((Some(1), Some(7)), (Some(1), Some(7))));
        assert!(!fits((Some(1), Some(7)), (Some(1), Some(8))));
        assert!(!fits((Some(1), Some(7)), (Some(1), None)));
        assert!(!fits((Some(1), Some(7)), (Some(2), Some(7))));
        assert!(fits((None, Some(7)), (None, Some(7))));
        assert!(!fits((None, Some(7)), (Some(1), Some(7))));
    }
}
