//! CommaBird's tray silhouette has transparent cutouts for the eye and comma.
//!
//! On a Mac it is a template image: macOS colours it to match the menu bar,
//! light or dark. Windows does not recolour tray icons, so there it is white
//! on a dark taskbar and near-black on a light one, and redrawn when the user
//! switches the taskbar between them. Linux panels don't recolour them
//! either: white on a dark panel, near-black on a light one.

use tauri::image::Image;

/// Bake the same mask into all three builds. Average alpha across each
/// destination pixel so the eye stays round even at low taskbar resolutions.
pub fn glyph(size: u32, rgb: [u8; 3]) -> Image<'static> {
    const BIRD: Image<'_> = tauri::include_image!("icons/tray.png");
    let side = BIRD.width();
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let mut alpha = 0;
            let mut count = 0;
            for row in y * side / size..((y + 1) * side).div_ceil(size) {
                for col in x * side / size..((x + 1) * side).div_ceil(size) {
                    alpha += BIRD.rgba()[((row * side + col) * 4 + 3) as usize] as u32;
                    count += 1;
                }
            }
            rgba.extend_from_slice(&rgb);
            rgba.push(((alpha + count / 2) / count) as u8);
        }
    }
    Image::new_owned(rgba, size, size)
}

/// The Mac tray image: black, used as a template so macOS picks the colour.
#[cfg(target_os = "macos")]
pub fn for_menu_bar() -> Image<'static> {
    // 36 pixels is 18 points on a Retina menu bar, the height macOS draws.
    glyph(36, [0, 0, 0])
}

/// The Windows tray image for the taskbar as it is now, at the size Windows
/// draws tray icons on this screen.
#[cfg(windows)]
pub fn for_taskbar(light: bool) -> Image<'static> {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSMICON};
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) };
    let size = if size >= 16 { size as u32 } else { 16 };
    glyph(size, if light { [0x1c, 0x1c, 0x1c] } else { [0xff, 0xff, 0xff] })
}

/// Whether the Windows taskbar is in light mode. Windows keeps this apart
/// from the apps' light or dark choice; a missing value means dark, the
/// default.
#[cfg(windows)]
pub fn taskbar_is_light() -> bool {
    use windows::core::w;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
    let mut value: u32 = 0;
    let mut len = std::mem::size_of::<u32>() as u32;
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut core::ffi::c_void),
            Some(&mut len),
        )
    };
    read.is_ok() && value == 1
}

/// Redraws the tray icon whenever the taskbar switches between light and dark.
/// Waits on Windows to say the theme's settings changed, so it sleeps
/// otherwise; asks every 2 s only if Windows can't say.
#[cfg(windows)]
pub fn spawn_theme_watcher(app: tauri::AppHandle) {
    use std::time::Duration;
    use windows::core::w;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{RegNotifyChangeKeyValue, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_NOTIFY, REG_NOTIFY_CHANGE_LAST_SET};
    std::thread::spawn(move || {
        let mut key = HKEY::default();
        let opened = unsafe {
            RegOpenKeyExW(HKEY_CURRENT_USER, w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"), None, KEY_NOTIFY, &mut key)
        } == ERROR_SUCCESS;
        let mut light = taskbar_is_light();
        loop {
            // Blocks until a value under the key is written (the key handle
            // is kept for good: this thread lives as long as the app).
            let waited = opened && unsafe { RegNotifyChangeKeyValue(key, false, REG_NOTIFY_CHANGE_LAST_SET, None, false) } == ERROR_SUCCESS;
            // A theme switch writes several values in a row; also the pace
            // when Windows can't say.
            std::thread::sleep(if waited { Duration::from_millis(300) } else { Duration::from_secs(2) });
            let now = taskbar_is_light();
            if now != light {
                light = now;
                if let Some(tray) = app.tray_by_id("commabird") {
                    let _ = tray.set_icon(Some(for_taskbar(light)));
                }
            }
        }
    });
}

/// The Linux tray image for the panel's colour as CommaBird starts.
#[cfg(target_os = "linux")]
pub fn for_panel() -> Image<'static> {
    glyph(32, if panel_is_light() { [0x1c, 0x1c, 0x1c] } else { [0xff, 0xff, 0xff] })
}

/// Whether the panel is light: read off the screen, or else from the
/// settings (Xfce's panel has its own dark mode, otherwise the desktop theme
/// decides). Most panels are dark.
#[cfg(target_os = "linux")]
fn panel_is_light() -> bool {
    if let Some(b) = crate::x11::panel_brightness() {
        return b > 0.5;
    }
    let run = |cmd: &str, args: &[&str]| {
        std::process::Command::new(cmd)
            .args(args)
            .stderr(std::process::Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_lowercase())
    };
    let xfce = run("xfconf-query", &["-c", "xfce4-panel", "-p", "/panels/dark-mode"]);
    if xfce.as_deref() == Some("true") {
        return false;
    }
    let theme = run("xfconf-query", &["-c", "xsettings", "-p", "/Net/ThemeName"])
        .or_else(|| run("gsettings", &["get", "org.gnome.desktop.interface", "gtk-theme"]))
        .unwrap_or_default();
    let on_xfce = std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.to_lowercase().contains("xfce"));
    if xfce.is_some() || on_xfce {
        return !theme.contains("dark");
    }
    let scheme = run("gsettings", &["get", "org.gnome.desktop.interface", "color-scheme"]).unwrap_or_default();
    // GNOME's top bar is black whatever the theme; KDE's Breeze follows it.
    let kde = std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.to_lowercase().contains("kde"));
    kde && !scheme.contains("dark") && !theme.contains("dark")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_keeps_the_eye_and_comma_clear_in_both_themes() {
        for size in [16u32, 18, 20, 24, 32, 36, 48] {
            let img = glyph(size, [255, 255, 255]);
            let a = |x: u32, y: u32| img.rgba()[((y * size + x) * 4 + 3) as usize];
            assert_eq!(a(0, 0), 0, "corner clear at {size}");
            assert_eq!(a(size - 1, size - 1), 0, "corner clear at {size}");
            let at = |x: f32, y: f32| a((size as f32 * x / 16.0) as u32, (size as f32 * y / 16.0) as u32);
            assert!(at(10.6, 4.7) < 45, "eye clear at {size}");
            assert!(at(6.6, 8.5) < 45, "comma clear at {size}");
            assert_eq!(at(10.5, 9.5), 255, "body solid at {size}");
            let dark = glyph(size, [28, 28, 28]);
            for (light, dark) in img.rgba().chunks_exact(4).zip(dark.rgba().chunks_exact(4)) {
                assert_eq!(dark, [28, 28, 28, light[3]]);
            }
        }
    }
}
