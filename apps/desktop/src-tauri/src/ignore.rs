//! Apps CommaBird ignores: with one of them in front, the hotkey does nothing
//! (a single-key hotkey goes straight to the app) and no pill or sound shows.
//! A watcher keeps an eye on the front app so the keyboard hook can answer
//! at once, and the hotkey handler checks again before starting.

use crate::config::IgnoredApp;
use crate::frontapp::FrontApp;
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// The app in front is on the list.
static IGNORED: AtomicBool = AtomicBool::new(false);
/// Its name, for the tray.
static NAME: Mutex<String> = Mutex::new(String::new());

/// The kind of computer this is, as stored with each ignored app.
pub fn platform() -> &'static str {
    if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    }
}

/// The entry for `app` on this kind of computer, if it's on the list.
pub fn find<'a>(list: &'a [IgnoredApp], app: &FrontApp) -> Option<&'a IgnoredApp> {
    list.iter().find(|i| i.matches(&app.id, platform()))
}

/// The app in front was on the list when last looked (at most a quarter of a
/// second ago). Cheap enough for the keyboard hook.
pub fn active() -> bool {
    IGNORED.load(Ordering::Relaxed)
}

/// The name of the ignored app in front, if one is.
pub fn active_name() -> Option<String> {
    active().then(|| NAME.lock().clone())
}

/// Looks at the front app right now. Returns its name when CommaBird should
/// stay out, and brings the watcher's answer up to date.
pub fn check_now(list: &[IgnoredApp]) -> Option<String> {
    if !list.iter().any(|i| i.platform == platform()) {
        return None;
    }
    let front = crate::frontapp::current()?;
    let hit = find(list, &front).map(|i| if i.name.is_empty() { front.name.clone() } else { i.name.clone() });
    IGNORED.store(hit.is_some(), Ordering::SeqCst);
    hit
}

/// Watches the front app while the list has anything for this computer.
/// `list` reads the current list; `changed` runs with the app's name when
/// an ignored app comes to the front, and with None when it goes away.
pub fn spawn_watcher<L, F>(list: L, changed: F)
where
    L: Fn() -> Vec<IgnoredApp> + Send + 'static,
    F: Fn(Option<String>) + Send + 'static,
{
    std::thread::Builder::new()
        .name("commabird-ignore".into())
        .spawn(move || {
            let mut last: Option<String> = None;
            loop {
                let list = list();
                let mine = list.iter().any(|i| i.platform == platform());
                let now = if mine {
                    crate::frontapp::current().and_then(|f| find(&list, &f).map(|i| if i.name.is_empty() { f.name } else { i.name.clone() }))
                } else {
                    None
                };
                if let Some(n) = &now {
                    *NAME.lock() = n.clone();
                }
                IGNORED.store(now.is_some(), Ordering::SeqCst);
                if now != last {
                    match &now {
                        Some(n) => crate::diag::log(&format!("{n} is in front, and CommaBird ignores it")),
                        None if last.is_some() => crate::diag::log("left the ignored app"),
                        None => {}
                    }
                    changed(now.clone());
                    last = now;
                }
                // Linux asks the X server afresh each time, so a little less often.
                let every = if cfg!(target_os = "linux") { 400 } else { 250 };
                std::thread::sleep(Duration::from_millis(if mine { every } else { 800 }));
            }
        })
        .ok();
}
