//! Which app the user is dictating into, so CommaBird can match its style
//! (casual in chat, polished in email, exact in code).

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FrontApp {
    /// Stable lowercase id: the exe name without ".exe" on Windows, the
    /// bundle id on macOS (e.g. "slack", "com.tinyspeck.slackmacgap").
    pub id: String,
    /// What people call it ("Slack").
    pub name: String,
    /// Window title, when available (Windows only). Lets browser tabs like
    /// Gmail count as email.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
}

/// CommaBird's own window ("commabird-source" on Windows, its bundle id on macOS).
pub fn is_own_window(app: &FrontApp) -> bool {
    matches!(app.id.as_str(), "commabird-source" | "commabird" | crate::config::APP_ID)
}

/// Built-in guesses. Users can override any app in Settings.
pub fn default_style(app: &FrontApp) -> Option<&'static str> {
    let id = app.id.to_lowercase();
    let title = app.title.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| id.contains(w));
    // Terminals and code editors: keep every word exactly as spoken.
    // Match the editor name, not the first four letters of "Codex".
    let vs_code = id.split(|c: char| !c.is_ascii_alphanumeric()).any(|part| matches!(part, "code" | "vscode"));
    if vs_code || has(&[
        "windowsterminal", "powershell", "pwsh", "cmd", "conhost", "wezterm", "alacritty", "ghostty", "kitty",
        "com.apple.terminal", "iterm", "warp", "hyper", "cursor", "windsurf", "zed", "sublime", "idea",
        "pycharm", "webstorm", "rider", "clion", "goland", "jetbrains", "xcode", "devenv", "notepad++", "nvim",
        // Linux terminals and editors.
        "terminal", "konsole", "xterm", "rxvt", "tilix", "terminator", "kate", "geany",
    ]) {
        return Some("verbatim");
    }
    // Chat apps: relaxed.
    if has(&[
        "slack", "discord", "whatsapp", "telegram", "signal", "mobilesms", "messages", "messenger", "teams", "zoom",
        "beeper", "imessage",
    ]) {
        return Some("casual");
    }
    // Email and documents: polished.
    if has(&[
        "outlook", "olk", "com.apple.mail", "thunderbird", "spark", "superhuman", "winword", "com.microsoft.word", "pages", "airmail",
        "mimestream", "evolution", "geary", "libreoffice-writer",
    ]) {
        return Some("polished");
    }
    // Browser tabs, by window title.
    if !title.is_empty() {
        if ["gmail", "outlook", "proton mail", "fastmail", "google docs"].iter().any(|w| title.contains(w)) {
            return Some("polished");
        }
        if ["slack", "discord", "whatsapp", "messenger", "telegram"].iter().any(|w| title.contains(w)) {
            return Some("casual");
        }
    }
    None
}

#[cfg(windows)]
pub fn current() -> Option<FrontApp> {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::{CloseHandle, HWND};
    use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowTextW};
    unsafe {
        let hwnd: HWND = GetForegroundWindow();
        if hwnd.0.is_null() {
            return None;
        }
        let mut buf = [0u16; 512];
        let n = GetWindowTextW(hwnd, &mut buf);
        let title = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
        // Store apps (Calculator, Settings) run inside an ApplicationFrameHost window.
        let pid = crate::apppick::real_pid(hwnd);
        if pid == 0 {
            return None;
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut path = [0u16; 1024];
        let mut len = path.len() as u32;
        let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(process);
        if !ok {
            return None;
        }
        let full = String::from_utf16_lossy(&path[..len as usize]);
        let file = full.rsplit(['\\', '/']).next().unwrap_or(&full).to_string();
        let stem = file.strip_suffix(".exe").or_else(|| file.strip_suffix(".EXE")).unwrap_or(&file).to_string();
        Some(FrontApp { id: stem.to_lowercase(), name: pretty(&stem), title })
    }
}

#[cfg(target_os = "macos")]
pub fn current() -> Option<FrontApp> {
    let found = crate::axmac::front()
        .filter(|f| !f.id.is_empty())
        .map(|f| (f.id, f.name))
        .or_else(lsappinfo_front);
    let (id, name) = found?;
    let name = if name.is_empty() { id.clone() } else { name };
    Some(FrontApp { id: id.to_lowercase(), name, title: String::new() })
}

#[cfg(target_os = "macos")]
fn lsappinfo_front() -> Option<(String, String)> {
    use std::process::Command;
    let asn = Command::new("lsappinfo").arg("front").output().ok()?;
    let asn = String::from_utf8_lossy(&asn.stdout).trim().to_string();
    if asn.is_empty() {
        return None;
    }
    let out = Command::new("lsappinfo").args(["info", "-only", "bundleid", "-only", "name", &asn]).output().ok()?;
    parse_lsappinfo(&String::from_utf8_lossy(&out.stdout))
}

/// The bundle id and name from `lsappinfo info` output:
/// `"Claude" ASN:0x0-0x2e10b0dd: (in front)` then `bundleID="com.anthropic.claudefordesktop"`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn parse_lsappinfo(text: &str) -> Option<(String, String)> {
    let id = text.lines().find_map(|l| {
        let v = l.trim().strip_prefix("bundleID=")?;
        let v = v.trim().strip_prefix('"')?.strip_suffix('"')?;
        (!v.is_empty()).then(|| v.to_string())
    })?;
    let name = text
        .lines()
        .next()
        .and_then(|l| l.trim().strip_prefix('"')?.split_once('"').map(|(n, _)| n.to_string()))
        .unwrap_or_default();
    Some((id, name))
}

/// Linux (X11): the window's WM_CLASS names the app ("Firefox",
/// "Xfce4-terminal"), the same name its launcher uses; the program's file
/// name stands in when a window has none.
#[cfg(target_os = "linux")]
pub fn current() -> Option<FrontApp> {
    let f = crate::x11::front()?;
    if f.pid == std::process::id() {
        return Some(FrontApp { id: "commabird-source".into(), name: "CommaBird Source".into(), title: f.title });
    }
    let class = [&f.class, &f.instance].into_iter().find(|c| !c.is_empty()).cloned();
    let id = class.or_else(|| crate::x11::process_name(f.pid))?;
    Some(FrontApp { id: id.to_lowercase(), name: pretty(&id), title: f.title })
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub fn current() -> Option<FrontApp> {
    None
}

/// "msedge" -> "Microsoft Edge", "slack" -> "Slack".
#[allow(dead_code)]
pub(crate) fn pretty(stem: &str) -> String {
    let known = [
        ("commabird-source", "CommaBird Source"),
        ("commabird", "CommaBird"),
        ("msedge", "Microsoft Edge"),
        ("chrome", "Google Chrome"),
        ("firefox", "Firefox"),
        ("windowsterminal", "Windows Terminal"),
        ("winword", "Word"),
        ("excel", "Excel"),
        ("olk", "Outlook"),
        ("outlook", "Outlook"),
        ("ms-teams", "Teams"),
        ("code", "VS Code"),
        ("explorer", "File Explorer"),
        ("notepad", "Notepad"),
        // Linux window classes.
        ("google-chrome", "Google Chrome"),
        ("xfce4-terminal", "Terminal"),
        ("gnome-terminal", "Terminal"),
        ("libreoffice-writer", "LibreOffice Writer"),
        ("libreoffice-calc", "LibreOffice Calc"),
        ("thunar", "Thunar"),
        ("mousepad", "Mousepad"),
        ("navigator", "Firefox"),
    ];
    let lower = stem.to_lowercase();
    if let Some((_, name)) = known.iter().find(|(k, _)| *k == lower) {
        return name.to_string();
    }
    let mut c = stem.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn app(id: &str, title: &str) -> FrontApp {
        FrontApp { id: id.into(), name: id.into(), title: title.into() }
    }
    #[test]
    fn recognizes_commabird_by_executable_or_bundle_identifier() {
        for id in [crate::config::APP_ID, "commabird-source", "commabird"] {
            assert!(is_own_window(&app(id, "")));
        }
        assert!(!is_own_window(&app("codex", "CommaBird")));
    }

    #[test]
    fn codex_keeps_normal_cleanup_while_code_editors_stay_verbatim() {
        for id in ["Codex", "com.openai.codex"] {
            assert_eq!(default_style(&app(id, "")), None, "{id}");
        }
        for id in ["Code", "Code - Insiders", "com.microsoft.VSCode", "code-oss", "com.apple.dt.Xcode"] {
            assert_eq!(default_style(&app(id, "")), Some("verbatim"), "{id}");
        }
    }

    #[test]
    fn guesses() {
        assert_eq!(default_style(&app("slack", "")), Some("casual"));
        assert_eq!(default_style(&app("com.tinyspeck.slackmacgap", "")), Some("casual"));
        assert_eq!(default_style(&app("windowsterminal", "")), Some("verbatim"));
        assert_eq!(default_style(&app("msedge", "Inbox (3) - Gmail")), Some("polished"));
        assert_eq!(default_style(&app("notepad", "")), None);
        assert_eq!(default_style(&app("xfce4-terminal", "")), Some("verbatim"));
        assert_eq!(default_style(&app("thunderbird", "")), Some("polished"));
        assert_eq!(default_style(&app("firefox", "Inbox - Gmail — Mozilla Firefox")), Some("polished"));
        assert_eq!(default_style(&app("mousepad", "")), None);
    }

    #[test]
    fn reads_lsappinfo() {
        let out = "\"Claude\" ASN:0x0-0x2e10b0dd: (in front)\n    bundleID=\"com.anthropic.claudefordesktop\"\n    bundle path=[ NULL ] executable path=[ NULL ]\n";
        assert_eq!(parse_lsappinfo(out), Some(("com.anthropic.claudefordesktop".into(), "Claude".into())));
        let no_id = "[ NULL ] ASN:0x0-0x1: (in front)\n    bundleID=[ NULL ]\n";
        assert_eq!(parse_lsappinfo(no_id), None);
    }
}
