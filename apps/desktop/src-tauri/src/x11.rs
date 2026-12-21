//! Linux (X11): pressing keys in the front app, the modifier keys being held,
//! and which window is in front. Spoken straight to the X server over its
//! own protocol (x11rb), so CommaBird needs no xdotool or other helper.
//!
//! Wayland is not supported: there an app can't press keys in other apps or
//! watch the keyboard, which is all CommaBird does.

use parking_lot::Mutex;
use std::time::Duration;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{Atom, AtomEnum, ConnectionExt as _, KeyButMask, Keycode, Keysym, Window};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

pub const XK_RETURN: Keysym = 0xff0d;
pub const XK_SHIFT_L: Keysym = 0xffe1;
pub const XK_CONTROL_L: Keysym = 0xffe3;
pub const XK_C: Keysym = 0x0063;
pub const XK_V: Keysym = 0x0076;

const KEY_PRESS: u8 = 2;
const KEY_RELEASE: u8 = 3;

/// Whether this session has an X server CommaBird can use (not Wayland only).
pub fn available() -> bool {
    std::env::var_os("DISPLAY").is_some_and(|d| !d.is_empty())
}

pub fn connect() -> Option<(RustConnection, usize)> {
    if !available() {
        return None;
    }
    match RustConnection::connect(None) {
        Ok(c) => Some(c),
        Err(e) => {
            log::warn!("can't reach the X server: {e}");
            None
        }
    }
}

pub fn atom(conn: &RustConnection, name: &str) -> Option<Atom> {
    Some(conn.intern_atom(false, name.as_bytes()).ok()?.reply().ok()?.atom)
}

/// The connection that presses keys, with the keyboard map it was made with.
struct Typist {
    conn: RustConnection,
    root: Window,
    min: Keycode,
    per: usize,
    syms: Vec<Keysym>,
}

static TYPIST: Mutex<Option<Typist>> = Mutex::new(None);

impl Typist {
    fn open() -> Option<Typist> {
        let (conn, screen) = connect()?;
        conn.xtest_get_version(2, 2).ok()?.reply().ok()?;
        let root = conn.setup().roots[screen].root;
        let mut t = Typist { conn, root, min: 8, per: 0, syms: Vec::new() };
        t.reload();
        Some(t)
    }

    /// Reads the keyboard map again (the user may switch layouts).
    fn reload(&mut self) {
        let setup = self.conn.setup();
        let (min, max) = (setup.min_keycode, setup.max_keycode);
        if let Ok(Ok(r)) = self.conn.get_keyboard_mapping(min, max - min + 1).map(|c| c.reply()) {
            self.min = min;
            self.per = r.keysyms_per_keycode as usize;
            self.syms = r.keysyms;
        }
    }

    /// The key that types `sym`, and whether it needs Shift.
    fn find(&self, sym: Keysym) -> Option<(Keycode, bool)> {
        if self.per == 0 {
            return None;
        }
        for level in 0..2.min(self.per) {
            for (i, row) in self.syms.chunks(self.per).enumerate() {
                if row[level] == sym {
                    return Some((self.min + i as u8, level == 1));
                }
            }
        }
        None
    }

    /// A key with nothing on it, to borrow for a character the layout lacks.
    fn spare(&self) -> Option<Keycode> {
        self.syms.chunks(self.per.max(1)).enumerate().rev().find(|(_, row)| row.iter().all(|s| *s == 0)).map(|(i, _)| self.min + i as u8)
    }

    fn key(&self, code: Keycode, down: bool) {
        note_pressed(code);
        let _ = self.conn.xtest_fake_input(if down { KEY_PRESS } else { KEY_RELEASE }, code, 0, self.root, 0, 0, 0);
    }

    /// Waits until the server has handled everything sent so far.
    fn sync(&self) {
        let _ = self.conn.flush();
        if let Ok(c) = self.conn.get_input_focus() {
            let _ = c.reply();
        }
    }

    fn tap(&self, code: Keycode, shift: Option<Keycode>) {
        if let Some(s) = shift {
            self.key(s, true);
        }
        self.key(code, true);
        self.key(code, false);
        if let Some(s) = shift {
            self.key(s, false);
        }
    }
}

// ---- keys CommaBird pressed itself -----------------------------------------------
//
// Keys pressed by software all come from one XTEST keyboard: CommaBird's own
// Ctrl+V, but also keyboard sharing (Input Leap, Barrier, Synergy, Deskflow)
// and remote desktops, which is how some people type on this computer. So
// the hotkey watcher only skips the keys CommaBird itself pressed a moment ago.

/// Keys CommaBird pressed, with when (ms on `clock`).
static PRESSED: Mutex<Vec<(Keycode, u64)>> = Mutex::new(Vec::new());
/// How long after CommaBird presses a key its echo can still arrive.
const ECHO_MS: u64 = 500;

fn now_ms() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64
}

/// Notes a key CommaBird is about to press (or let go of).
pub fn note_pressed(code: Keycode) {
    let now = now_ms();
    let mut p = PRESSED.lock();
    p.retain(|(_, at)| now.saturating_sub(*at) < ECHO_MS);
    p.push((code, now));
}

/// Whether a key event from the software keyboard is CommaBird's own.
pub fn pressed_by_commabird(code: u32) -> bool {
    let now = now_ms();
    PRESSED.lock().iter().any(|(c, at)| u32::from(*c) == code && now.saturating_sub(*at) < ECHO_MS)
}

fn with_typist<T>(f: impl FnOnce(&mut Typist) -> T) -> Option<T> {
    let mut slot = TYPIST.lock();
    if slot.is_none() {
        *slot = Typist::open();
    }
    let t = slot.as_mut()?;
    t.reload();
    Some(f(t))
}

/// Presses `mods` (keysyms) and taps `key`, then lets go: Ctrl+V and friends.
pub fn chord(mods: &[Keysym], key: Keysym) -> bool {
    with_typist(|t| {
        let Some((code, _)) = t.find(key) else { return false };
        let mods: Vec<Keycode> = mods.iter().filter_map(|m| t.find(*m).map(|(c, _)| c)).collect();
        for m in &mods {
            t.key(*m, true);
        }
        t.key(code, true);
        t.key(code, false);
        for m in mods.iter().rev() {
            t.key(*m, false);
        }
        t.sync();
        true
    })
    .unwrap_or(false)
}

/// Taps one key `n` times, in batches so slow apps keep up.
pub fn tap_times(key: Keysym, n: usize) -> bool {
    with_typist(|t| {
        let Some((code, _)) = t.find(key) else { return false };
        for i in 0..n {
            t.tap(code, None);
            if i % 40 == 39 {
                t.sync();
                std::thread::sleep(Duration::from_millis(15));
            }
        }
        t.sync();
        true
    })
    .unwrap_or(false)
}

/// The X keysym for a character (Latin-1 is itself, the rest is Unicode).
fn keysym_for(ch: char) -> Keysym {
    match ch {
        '\n' => XK_RETURN,
        '\t' => 0xff09,
        c if (c as u32) < 0x100 => c as u32,
        c => 0x0100_0000 + c as u32,
    }
}

/// Types text one key at a time, for apps that ignore paste (game chat).
/// Characters the keyboard layout has go as real key presses; anything else
/// borrows a spare key for a moment, the way xdotool does.
pub fn type_text(text: &str, ready: impl Fn() -> bool) -> bool {
    with_typist(|t| {
        let shift = t.find(XK_SHIFT_L).map(|(c, _)| c);
        for ch in text.chars() {
            if !ready() { return false; }
            let sym = keysym_for(ch);
            if let Some((code, shifted)) = t.find(sym) {
                t.tap(code, if shifted { shift } else { None });
            } else if let Some(spare) = t.spare() {
                let per = t.per.max(1) as u8;
                let _ = t.conn.change_keyboard_mapping(1, spare, per, &vec![sym; per as usize]);
                t.sync();
                std::thread::sleep(Duration::from_millis(20));
                let ok = ready();
                if ok { t.tap(spare, None); }
                t.sync();
                std::thread::sleep(Duration::from_millis(20));
                let _ = t.conn.change_keyboard_mapping(1, spare, per, &vec![0; per as usize]);
                if !ok {
                    t.sync();
                    return false;
                }
            } else {
                return false;
            }
            t.sync();
            // Games read input once a frame; give each key a frame or so.
            std::thread::sleep(Duration::from_millis(12));
        }
        true
    }).unwrap_or(false)
}

/// The modifier keys held right now (Shift, Ctrl, Alt = Mod1, Super = Mod4).
pub fn modifiers() -> KeyButMask {
    with_typist(|t| t.conn.query_pointer(t.root).ok().and_then(|c| c.reply().ok()).map(|r| r.mask))
        .flatten()
        .unwrap_or_default()
}

pub fn shift_held() -> bool {
    modifiers().contains(KeyButMask::SHIFT)
}

pub fn ctrl_alt_shift_super_held() -> bool {
    let m = modifiers();
    [KeyButMask::SHIFT, KeyButMask::CONTROL, KeyButMask::MOD1, KeyButMask::MOD4].iter().any(|k| m.contains(*k))
}

pub fn alt_or_super_held() -> bool {
    let m = modifiers();
    m.contains(KeyButMask::MOD1) || m.contains(KeyButMask::MOD4)
}

// ---- the window in front ------------------------------------------------------

#[derive(Clone, Debug, Default)]
pub struct Front {
    pub window: Window,
    pub pid: u32,
    /// WM_CLASS: instance ("xfce4-terminal", "Navigator") and class ("Xfce4-terminal", "firefox").
    pub instance: String,
    pub class: String,
    pub title: String,
}

fn prop(conn: &RustConnection, win: Window, name: Atom, ty: impl Into<Atom>) -> Option<Vec<u8>> {
    let r = conn.get_property(false, win, name, ty, 0, 4096).ok()?.reply().ok()?;
    (r.format != 0).then_some(r.value)
}

/// The active window (as the window manager says), its process and names.
pub fn front() -> Option<Front> {
    let (conn, screen) = connect()?;
    let root = conn.setup().roots[screen].root;
    let active = atom(&conn, "_NET_ACTIVE_WINDOW")?;
    let v = prop(&conn, root, active, AtomEnum::WINDOW)?;
    let window = u32::from_ne_bytes(v.get(..4)?.try_into().ok()?);
    if window == 0 {
        return None;
    }
    let pid = atom(&conn, "_NET_WM_PID")
        .and_then(|a| prop(&conn, window, a, AtomEnum::CARDINAL))
        .and_then(|v| Some(u32::from_ne_bytes(v.get(..4)?.try_into().ok()?)))
        .unwrap_or(0);
    let class = prop(&conn, window, AtomEnum::WM_CLASS.into(), AtomEnum::STRING).unwrap_or_default();
    let mut parts = class.split(|b| *b == 0).map(|p| String::from_utf8_lossy(p).to_string());
    let instance = parts.next().unwrap_or_default();
    let class = parts.next().unwrap_or_default();
    let utf8 = atom(&conn, "UTF8_STRING");
    let title = atom(&conn, "_NET_WM_NAME")
        .zip(utf8)
        .and_then(|(a, u)| prop(&conn, window, a, u))
        .or_else(|| prop(&conn, window, AtomEnum::WM_NAME.into(), AtomEnum::STRING))
        .map(|v| String::from_utf8_lossy(&v).to_string())
        .unwrap_or_default();
    Some(Front { window, pid, instance, class, title })
}

/// How bright the desktop panel is (0 black, 1 white), read from the screen:
/// panels sit outside the work area the window manager reports, and most of
/// a panel is background, so the middle value across it is its colour.
pub fn panel_brightness() -> Option<f32> {
    use x11rb::protocol::xproto::ImageFormat;
    let (conn, screen) = connect()?;
    let s = &conn.setup().roots[screen];
    let (root, sw, sh) = (s.root, s.width_in_pixels as u32, s.height_in_pixels as u32);
    let area = prop(&conn, root, atom(&conn, "_NET_WORKAREA")?, AtomEnum::CARDINAL)?;
    let n = |i: usize| area.get(i * 4..i * 4 + 4).and_then(|b| b.try_into().ok()).map(u32::from_ne_bytes);
    let (y, h) = (n(1)?, n(3)?);
    // A top panel, else a bottom one.
    let (top, height) = if y > 0 { (0, y) } else if y + h < sh { (y + h, sh - y - h) } else { return None };
    let row = (top + height / 2) as i16;
    let img = conn.get_image(ImageFormat::Z_PIXMAP, root, 0, row, sw as u16, 1, !0).ok()?.reply().ok()?;
    if img.depth < 24 || img.data.len() < sw as usize * 4 {
        return None;
    }
    // 32 bits a pixel: blue, green, red, unused.
    let mut lum: Vec<f32> = img.data.chunks(4).map(|p| (0.0722 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.2126 * p[2] as f32) / 255.0).collect();
    lum.sort_by(|a, b| a.total_cmp(b));
    lum.get(lum.len() / 2).copied()
}

/// The program behind a process: "/usr/bin/xfce4-terminal" -> "xfce4-terminal".
pub fn process_name(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    let exe = std::fs::read_link(format!("/proc/{pid}/exe")).ok();
    let name = exe
        .as_ref()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().to_string())
        .or_else(|| std::fs::read_to_string(format!("/proc/{pid}/comm")).ok().map(|s| s.trim().to_string()))?;
    (!name.is_empty()).then_some(name)
}

/// Terminals paste with Ctrl+Shift+V (Ctrl+V is a control character there).
pub fn is_terminal(f: &Front) -> bool {
    let names = [f.instance.to_lowercase(), f.class.to_lowercase()];
    const TERMINALS: [&str; 18] = [
        "terminal", "konsole", "xterm", "uxterm", "rxvt", "tilix", "terminator", "alacritty", "kitty", "wezterm", "ghostty",
        "guake", "tilda", "yakuake", "sakura", "lxterminal", "qterminal", "terminology",
    ];
    names.iter().any(|n| TERMINALS.iter().any(|t| n.contains(t)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keysyms() {
        assert_eq!(keysym_for('a'), 0x61);
        assert_eq!(keysym_for('é'), 0xe9);
        assert_eq!(keysym_for('€'), 0x0100_20ac);
        assert_eq!(keysym_for('\n'), XK_RETURN);
    }

    #[test]
    fn terminals() {
        let f = |i: &str, c: &str| Front { instance: i.into(), class: c.into(), ..Default::default() };
        assert!(is_terminal(&f("xfce4-terminal", "Xfce4-terminal")));
        assert!(is_terminal(&f("gnome-terminal-server", "Gnome-terminal")));
        assert!(is_terminal(&f("Alacritty", "Alacritty")));
        assert!(!is_terminal(&f("Navigator", "firefox")));
        assert!(!is_terminal(&f("mousepad", "Mousepad")));
    }
}
