//! Game mode: notices when a game is in front. By default CommaBird then steps
//! aside, so the hotkey (Right Ctrl is a common crouch key) goes to the game
//! and no pill or sound gets in the way. With game chat switched on, the
//! hotkey dictates into the game's chat instead, typed key by key because
//! most games ignore paste.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::Duration;

const OFF: u8 = 0;
const PAUSE: u8 = 1;
const CHAT: u8 = 2;

static MODE: AtomicU8 = AtomicU8::new(PAUSE);
static IN_GAME: AtomicBool = AtomicBool::new(false);

/// "off", "pause" or "chat", from settings.
pub fn set_mode(mode: &str) {
    let m = match mode {
        "off" => OFF,
        "chat" => CHAT,
        _ => PAUSE,
    };
    MODE.store(m, Ordering::SeqCst);
    if m == OFF {
        IN_GAME.store(false, Ordering::SeqCst);
    }
}

/// A game is in front and CommaBird should stay out of the way.
pub fn paused() -> bool {
    MODE.load(Ordering::Relaxed) == PAUSE && IN_GAME.load(Ordering::Relaxed)
}

/// A game is in front and the hotkey dictates into its chat.
pub fn chat() -> bool {
    MODE.load(Ordering::Relaxed) == CHAT && IN_GAME.load(Ordering::Relaxed)
}

/// Watches the front window. `changed` runs when a game comes to the front
/// or goes away, e.g. to update the tray.
pub fn spawn_watcher<F: Fn(bool) + Send + 'static>(changed: F) {
    std::thread::Builder::new()
        .name("commabird-games".into())
        .spawn(move || {
            let mut last = false;
            loop {
                let now = MODE.load(Ordering::Relaxed) != OFF && imp::game_in_front();
                IN_GAME.store(now, Ordering::SeqCst);
                if now != last {
                    crate::diag::log(&format!("game in front: {now}"));
                    changed(now);
                    last = now;
                }
                std::thread::sleep(Duration::from_millis(if cfg!(windows) { 700 } else { 1500 }));
            }
        })
        .ok();
}

/// Folders that only hold games.
fn game_folder(path: &str) -> bool {
    let p = path.to_lowercase().replace('\\', "/");
    [
        "/steamapps/common/",
        "/epic games/",
        "/xboxgames/",
        "/windowsapps/microsoft.minecraft",
        "/riot games/",
        "/gog galaxy/games/",
        "/gog games/",
        "/ea games/",
        "/ubisoft game launcher/games/",
        "/battle.net/",
        "/blizzard entertainment/",
        "/rockstar games/",
        "/roblox/versions/",
        "/minecraft launcher/",
    ]
    .iter()
    .any(|f| p.contains(f))
        // Store launchers themselves aren't games.
        && !["steam.exe", "epicgameslauncher.exe", "battle.net.exe", "riotclientservices.exe", "galaxyclient.exe"]
            .iter()
            .any(|exe| p.ends_with(exe))
}

/// Apps that go full screen but aren't games: browsers, video, slides, code.
fn never_a_game(exe: &str) -> bool {
    let e = exe.to_lowercase();
    [
        "chrome", "msedge", "firefox", "brave", "opera", "vivaldi", "arc", "explorer", "vlc", "mpc-hc", "potplayer",
        "wmplayer", "powerpnt", "winword", "excel", "olk", "outlook", "code", "cursor", "devenv", "teams", "zoom",
        "slack", "discord", "obs64", "photos", "applicationframehost", "commabird", "commabird-source", "lockapp", "searchhost",
        "shellexperiencehost", "startmenuexperiencehost", "textinputhost", "windowsterminal",
    ]
    .iter()
    .any(|n| e == *n)
}

#[cfg(windows)]
mod imp {
    use super::*;
    use windows::core::PWSTR;
    use windows::Win32::Foundation::{CloseHandle, RECT};
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId, GWL_STYLE, WS_CAPTION};

    pub fn game_in_front() -> bool {
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.0.is_null() {
                return false;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == 0 || pid == std::process::id() {
                return false;
            }
            let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
            let _ = CloseHandle(process);
            if !ok {
                return false;
            }
            let path = String::from_utf16_lossy(&buf[..len as usize]);
            if game_folder(&path) {
                return true;
            }
            let file = path.rsplit(['\\', '/']).next().unwrap_or(&path);
            let exe = file.strip_suffix(".exe").or_else(|| file.strip_suffix(".EXE")).unwrap_or(file);
            if never_a_game(exe) {
                return false;
            }
            // Exclusive full screen (DirectX).
            if SHQueryUserNotificationState().is_ok_and(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN) {
                return true;
            }
            // Borderless full screen: no title bar and covering the whole monitor.
            let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
            if style & WS_CAPTION.0 == WS_CAPTION.0 {
                return false;
            }
            let mut r = RECT::default();
            if GetWindowRect(hwnd, &mut r).is_err() {
                return false;
            }
            let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            if !GetMonitorInfoW(mon, &mut info).as_bool() {
                return false;
            }
            let m = info.rcMonitor;
            r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use std::process::Command;
    use std::sync::Mutex;

    /// The last front app and whether it was a game, so each app is only
    /// looked up once.
    static CACHE: Mutex<Option<(String, bool)>> = Mutex::new(None);

    pub fn game_in_front() -> bool {
        let Ok(out) = Command::new("lsappinfo").arg("front").output() else { return false };
        let asn = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if asn.is_empty() {
            return false;
        }
        if let Some((a, g)) = CACHE.lock().ok().and_then(|c| c.clone()) {
            if a == asn {
                return g;
            }
        }
        let game = is_game(&asn);
        if let Ok(mut c) = CACHE.lock() {
            *c = Some((asn, game));
        }
        game
    }

    fn is_game(asn: &str) -> bool {
        let Ok(out) = Command::new("lsappinfo").args(["info", "-only", "bundlepath", asn]).output() else { return false };
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        let Some(path) = text.split_once('=').map(|(_, v)| v.trim().trim_matches('"').to_string()) else { return false };
        if path.is_empty() || path.contains("CommaBird.app") || path.contains("CommaBird Source.app") {
            return false;
        }
        if game_folder(&path) {
            return true;
        }
        // Apps declare their App Store category in Info.plist.
        let Ok(out) = Command::new("/usr/bin/plutil")
            .args(["-extract", "LSApplicationCategoryType", "raw", "-o", "-", &format!("{path}/Contents/Info.plist")])
            .output()
        else {
            return false;
        };
        let cat = String::from_utf8_lossy(&out.stdout).to_lowercase();
        cat.contains("games") && !never_a_game(path.rsplit('/').next().unwrap_or("").trim_end_matches(".app"))
    }
}

/// Linux: Steam games (native and Proton) run from steamapps/common.
#[cfg(target_os = "linux")]
mod imp {
    use super::*;

    pub fn game_in_front() -> bool {
        let Some(f) = crate::x11::front() else { return false };
        if f.pid == 0 || f.pid == std::process::id() {
            return false;
        }
        let exe = std::fs::read_link(format!("/proc/{}/exe", f.pid)).map(|p| p.display().to_string()).unwrap_or_default();
        let cmd = std::fs::read(format!("/proc/{}/cmdline", f.pid)).unwrap_or_default();
        let cmd = String::from_utf8_lossy(&cmd).replace('\0', " ");
        (game_folder(&exe) || game_folder(&cmd)) && !never_a_game(&f.class)
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
mod imp {
    pub fn game_in_front() -> bool {
        false
    }
}

/// Chat lines are short and casual: one line, no closing full stop.
pub fn chat_line(text: &str) -> String {
    let one = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match one.strip_suffix('.') {
        Some(s) if !s.ends_with('.') => s.to_string(),
        _ => one,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn folders_and_chat() {
        assert!(game_folder(r"C:\Program Files (x86)\Steam\steamapps\common\Counter-Strike Global Offensive\game\bin\win64\cs2.exe"));
        assert!(game_folder(r"D:\Epic Games\Fortnite\FortniteGame\Binaries\Win64\FortniteClient-Win64-Shipping.exe"));
        assert!(!game_folder(r"C:\Program Files (x86)\Steam\steam.exe"));
        assert!(!game_folder(r"C:\Program Files\Google\Chrome\Application\chrome.exe"));
        assert_eq!(chat_line("Good game, well played."), "Good game, well played");
        assert_eq!(chat_line("Wait for it..."), "Wait for it...");
        assert_eq!(chat_line("Push B\nnow!"), "Push B now!");
    }
}
