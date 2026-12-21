//! Linux (X11): CommaBird's own clipboard. On X the clipboard is not a store:
//! the app that copied keeps the text and hands it to each app that pastes.
//! So CommaBird owns the clipboard with a hidden window and answers every request
//! itself, for as long as nobody copies anything else. That is also how it
//! sees an app read a dictation (cliptx.rs waits for that before putting the
//! user's clipboard back).
//!
//! Only reads by the app in front count: clipboard managers (xfce4-clipman)
//! read every new clipboard at once, before the paste keystroke lands.

use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, PropMode, SelectionNotifyEvent, Window, WindowClass,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::CURRENT_TIME;

struct Owner {
    conn: RustConnection,
    window: Window,
    /// The bits of a window id that name the client (app) that made it.
    client_mask: u32,
    atoms: Atoms,
}

#[derive(Clone, Copy)]
struct Atoms {
    clipboard: Atom,
    targets: Atom,
    utf8: Atom,
    text: Atom,
    plain_utf8: Atom,
    plain: Atom,
}

struct Content {
    text: String,
    /// A dictation put there by cliptx (not the user's own text, restored).
    dictation: bool,
    /// Reads count only from this app (its client bits); 0 = any app.
    reader: u32,
}

static OWNER: OnceLock<Option<Arc<Owner>>> = OnceLock::new();
static CONTENT: Mutex<Option<Content>> = Mutex::new(None);
/// CommaBird owns the clipboard (until another app copies something).
static OWNED: AtomicBool = AtomicBool::new(false);
static READS: AtomicU64 = AtomicU64::new(0);

fn owner() -> Option<Arc<Owner>> {
    OWNER.get_or_init(|| start().map(Arc::new)).clone()
}

fn start() -> Option<Owner> {
    let (conn, screen) = crate::x11::connect()?;
    let root = conn.setup().roots[screen].root;
    let client_mask = !conn.setup().resource_id_mask;
    let window = conn.generate_id().ok()?;
    conn.create_window(0, window, root, -10, -10, 1, 1, 0, WindowClass::INPUT_OUTPUT, 0, &CreateWindowAux::new()).ok()?;
    let a = |n: &str| crate::x11::atom(&conn, n);
    let atoms = Atoms {
        clipboard: a("CLIPBOARD")?,
        targets: a("TARGETS")?,
        utf8: a("UTF8_STRING")?,
        text: a("TEXT")?,
        plain_utf8: a("text/plain;charset=utf-8")?,
        plain: a("text/plain")?,
    };
    conn.flush().ok()?;
    let owner = Owner { conn, window, client_mask, atoms };
    Some(owner)
}

fn ensure_serving() -> Option<Arc<Owner>> {
    static SERVING: std::sync::Once = std::sync::Once::new();
    let o = owner()?;
    SERVING.call_once(|| {
        let o = o.clone();
        std::thread::Builder::new().name("commabird-clipboard".into()).spawn(move || serve(&o)).ok();
    });
    Some(o)
}

/// Whether CommaBird can own the clipboard here.
pub fn supported() -> bool {
    owner().is_some()
}

/// Puts `text` on the clipboard. `dictation`: a paste that cliptx watches
/// (reads by the front app are counted); otherwise plain text that stays
/// until something else is copied (the user's own clipboard, put back).
pub fn set(text: &str, dictation: bool) -> bool {
    let Some(o) = ensure_serving() else { return false };
    let reader = if dictation { crate::x11::front().map(|f| f.window & o.client_mask).unwrap_or(0) } else { 0 };
    *CONTENT.lock() = Some(Content { text: text.to_string(), dictation, reader });
    let _ = o.conn.set_selection_owner(o.window, o.atoms.clipboard, CURRENT_TIME);
    let ok = owner_is_us(&o);
    OWNED.store(ok, Ordering::SeqCst);
    if !ok {
        *CONTENT.lock() = None;
    }
    ok
}

fn owner_is_us(o: &Owner) -> bool {
    o.conn.get_selection_owner(o.atoms.clipboard).ok().and_then(|c| c.reply().ok()).is_some_and(|r| r.owner == o.window)
}

/// Reads of the dictation by the app in front so far.
pub fn reads() -> u64 {
    READS.load(Ordering::SeqCst)
}

/// The clipboard still holds the dictation CommaBird put there.
pub fn holds_dictation() -> bool {
    let Some(o) = owner() else { return false };
    OWNED.load(Ordering::SeqCst) && CONTENT.lock().as_ref().is_some_and(|c| c.dictation) && owner_is_us(&o)
}

fn serve(o: &Owner) {
    loop {
        let ev = match o.conn.wait_for_event() {
            Ok(ev) => ev,
            Err(e) => {
                log::warn!("clipboard: lost the X server: {e}");
                OWNED.store(false, Ordering::SeqCst);
                return;
            }
        };
        match ev {
            Event::SelectionClear(e) if e.selection == o.atoms.clipboard => {
                OWNED.store(false, Ordering::SeqCst);
                *CONTENT.lock() = None;
            }
            Event::SelectionRequest(e) => {
                let property = if e.property == x11rb::NONE { e.target } else { e.property };
                let answered = if e.selection == o.atoms.clipboard { answer(o, e.requestor, property, e.target) } else { false };
                let notify = SelectionNotifyEvent {
                    response_type: x11rb::protocol::xproto::SELECTION_NOTIFY_EVENT,
                    sequence: 0,
                    time: e.time,
                    requestor: e.requestor,
                    selection: e.selection,
                    target: e.target,
                    property: if answered { property } else { x11rb::NONE },
                };
                let _ = o.conn.send_event(false, e.requestor, EventMask::NO_EVENT, notify);
                let _ = o.conn.flush();
            }
            _ => {}
        }
    }
}

/// Writes what was asked for onto the requesting window. False: can't.
fn answer(o: &Owner, requestor: Window, property: Atom, target: Atom) -> bool {
    let a = o.atoms;
    let guard = CONTENT.lock();
    let Some(content) = guard.as_ref() else { return false };
    if target == a.targets {
        let list = [a.targets, a.utf8, a.plain_utf8, AtomEnum::STRING.into(), a.text, a.plain];
        return o.conn.change_property32(PropMode::REPLACE, requestor, property, AtomEnum::ATOM, &list).is_ok();
    }
    let (bytes, ty): (Vec<u8>, Atom) = if target == a.utf8 || target == a.plain_utf8 || target == a.text {
        (content.text.as_bytes().to_vec(), if target == a.text { a.utf8 } else { target })
    } else if target == u32::from(AtomEnum::STRING) || target == a.plain {
        // Latin-1, as the old STRING type requires.
        (content.text.chars().map(|c| if (c as u32) < 0x100 { c as u8 } else { b'?' }).collect(), target)
    } else {
        return false;
    };
    // Bigger than one request can carry (tens of megabytes): decline.
    if bytes.len() + 64 > o.conn.maximum_request_bytes() {
        return false;
    }
    let ok = o.conn.change_property8(PropMode::REPLACE, requestor, property, ty, &bytes).is_ok();
    if ok && content.dictation && (content.reader == 0 || requestor & o.client_mask == content.reader) {
        READS.fetch_add(1, Ordering::SeqCst);
    }
    ok
}
