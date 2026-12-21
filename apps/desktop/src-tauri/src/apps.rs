//! Which other apps are on this computer, so the hotkey picker can name the
//! one a shortcut would clash with ("ChatGPT opens with ⌥Space too").
//! Only names, lowercased, and they never leave the computer.

/// Running apps (exe or bundle names), and on a Mac also what's in
/// Applications, since launchers like Raycast own their hotkey from login on.
pub fn present() -> Vec<String> {
    let mut names = imp::running();
    names.extend(imp::installed());
    names.retain(|n| !n.is_empty());
    names.sort();
    names.dedup();
    names
}

/// "ChatGPT.exe" or "Alfred 5.app" -> "chatgpt", "alfred 5".
fn clean(name: &str) -> String {
    let n = name.trim().to_lowercase();
    n.strip_suffix(".exe").or_else(|| n.strip_suffix(".app")).unwrap_or(&n).to_string()
}

/// The app a process belongs to: "/Applications/ChatGPT.app/Contents/MacOS/ChatGPT"
/// is "chatgpt", and so are its helpers inside the bundle.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn app_of(path: &str) -> String {
    let path = path.trim();
    let upto = path.find(".app/").map(|i| &path[..i]).unwrap_or(path);
    clean(upto.rsplit('/').next().unwrap_or(upto))
}

#[cfg(windows)]
mod imp {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};

    pub fn running() -> Vec<String> {
        let mut out = Vec::new();
        unsafe {
            let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
            let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            let mut ok = Process32FirstW(snap, &mut e).is_ok();
            while ok {
                let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
                out.push(super::clean(&String::from_utf16_lossy(&e.szExeFile[..len])));
                ok = Process32NextW(snap, &mut e).is_ok();
            }
            let _ = CloseHandle(snap);
        }
        out
    }

    pub fn installed() -> Vec<String> {
        Vec::new()
    }
}

#[cfg(target_os = "macos")]
mod imp {
    pub fn running() -> Vec<String> {
        let Ok(out) = std::process::Command::new("/bin/ps").args(["-axo", "comm="]).output() else { return Vec::new() };
        String::from_utf8_lossy(&out.stdout).lines().map(super::app_of).collect()
    }

    pub fn installed() -> Vec<String> {
        let mut dirs = vec![std::path::PathBuf::from("/Applications")];
        if let Some(home) = std::env::var_os("HOME") {
            dirs.push(std::path::Path::new(&home).join("Applications"));
        }
        dirs.iter()
            .filter_map(|d| std::fs::read_dir(d).ok())
            .flatten()
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| n.ends_with(".app"))
            .map(|n| super::clean(&n))
            .collect()
    }
}

#[cfg(target_os = "linux")]
mod imp {
    /// Program names of the running processes.
    pub fn running() -> Vec<String> {
        let Ok(dir) = std::fs::read_dir("/proc") else { return Vec::new() };
        dir.flatten()
            .filter(|e| e.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit()))
            .filter_map(|e| std::fs::read_to_string(e.path().join("comm")).ok())
            .map(|n| super::clean(&n))
            .collect()
    }

    pub fn installed() -> Vec<String> {
        Vec::new()
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
mod imp {
    pub fn running() -> Vec<String> {
        Vec::new()
    }

    pub fn installed() -> Vec<String> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_plain() {
        assert_eq!(clean("ChatGPT.exe"), "chatgpt");
        assert_eq!(clean("Alfred 5.app"), "alfred 5");
        assert_eq!(app_of("/Applications/ChatGPT.app/Contents/MacOS/ChatGPT"), "chatgpt");
        assert_eq!(app_of("/Applications/Raycast.app/Contents/Frameworks/Helper.app/Contents/MacOS/Helper"), "raycast");
        assert_eq!(app_of("/usr/sbin/cfprefsd"), "cfprefsd");
    }
}
