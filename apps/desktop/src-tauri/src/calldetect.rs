//! Which apps are using the mic right now, to offer to record a call when a
//! call app starts using it and to stop the recording when the call ends.
//! Windows says it through each mic's audio sessions, macOS through Core
//! Audio's process list (14+), Linux through PulseAudio's recording streams.

/// Call apps, by a piece of their program name, package or bundle id (lower case).
const CALL_APPS: &[(&str, &str)] = &[
    ("discord", "Discord"),
    ("com.hnc.discord", "Discord"),
    ("zoom", "Zoom"),
    ("us.zoom.xos", "Zoom"),
    ("ms-teams", "Teams"),
    ("msteams", "Teams"),
    ("teams", "Teams"),
    ("com.microsoft.teams", "Teams"),
    ("slack", "Slack"),
    ("com.tinyspeck.slackmacgap", "Slack"),
    ("webex", "Webex"),
    ("cisco-systems.spark", "Webex"),
    ("ciscocollabhost", "Webex"),
    ("com.apple.facetime", "FaceTime"),
    ("avconferenced", "FaceTime"),
    ("whatsapp", "WhatsApp"),
    ("signal", "Signal"),
    ("telegram", "Telegram"),
    ("skype", "Skype"),
    ("gotomeeting", "GoTo Meeting"),
    ("ringcentral", "RingCentral"),
    ("chrome", "Chrome"),
    ("com.google.chrome", "Chrome"),
    ("msedge", "Edge"),
    ("com.microsoft.edgemac", "Edge"),
    ("firefox", "Firefox"),
    ("org.mozilla.firefox", "Firefox"),
    ("com.apple.safari", "Safari"),
    // Safari's pages record through WebKit's media process.
    ("com.apple.webkit.gpu", "Safari"),
    ("company.thebrowser.browser", "Arc"),
    ("brave", "Brave"),
    ("com.brave.browser", "Brave"),
    ("vivaldi", "Vivaldi"),
    ("opera", "Opera"),
];

/// An app using the mic: its program path, package or bundle id.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct MicUser(pub String);

impl MicUser {
    /// The program's own name: the file name of a path, or the whole id.
    fn key(&self) -> String {
        let s = self.0.to_lowercase();
        let file = s.rsplit(['\\', '/', '#']).next().unwrap_or(&s).to_string();
        file.strip_suffix(".exe").map(str::to_string).unwrap_or(file)
    }

    /// The call app's name, when it is one.
    pub fn call_app(&self) -> Option<&'static str> {
        let key = self.key();
        if key.contains("commabird") {
            return None;
        }
        // Exact bundle ids first, then a piece of the name (Discord PTB's
        // program is DiscordPTB.exe, Teams' package MSTeams_8wekyb3d8bbwe).
        CALL_APPS
            .iter()
            .find(|(k, _)| key == *k)
            .or_else(|| CALL_APPS.iter().find(|(k, _)| k.len() >= 4 && key.contains(k)))
            .map(|(_, name)| *name)
    }
}

/// The apps using the mic now, or None where this system can't tell.
pub fn mic_users() -> Option<Vec<MicUser>> {
    imp::mic_users()
}

#[cfg(windows)]
mod imp {
    //! Windows' audio sessions on each mic: a program recording from one has
    //! an active session there. (The registry's mic list under
    //! CapabilityAccessManager, read until 0.18, isn't kept up to date by
    //! newer Windows builds: on a 26H2 PC it stopped changing in October 2026.)

    use super::MicUser;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows::core::Interface;
    use windows::Win32::Foundation::{CloseHandle, S_OK};
    use windows::Win32::Media::Audio::{
        eCapture, AudioSessionStateActive, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, MMDeviceEnumerator,
        DEVICE_STATE_ACTIVE,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };

    thread_local! {
        /// The watcher asks every 2 s: one device list serves them all, made
        /// again only after it fails (the audio service restarted).
        static DEVICES: RefCell<Option<IMMDeviceEnumerator>> = const { RefCell::new(None) };
    }

    /// The processes recording from a mic now, by id.
    fn recording() -> windows::core::Result<Vec<u32>> {
        let devices = DEVICES.with(|d| -> windows::core::Result<IMMDeviceEnumerator> {
            if let Some(e) = &*d.borrow() {
                return Ok(e.clone());
            }
            let e: IMMDeviceEnumerator = unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?
            };
            *d.borrow_mut() = Some(e.clone());
            Ok(e)
        })?;
        let r = sessions(&devices);
        if r.is_err() {
            DEVICES.with(|d| *d.borrow_mut() = None);
        }
        r
    }

    fn sessions(devices: &IMMDeviceEnumerator) -> windows::core::Result<Vec<u32>> {
        let mut out = Vec::new();
        unsafe {
            let mics = devices.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
            for i in 0..mics.GetCount()? {
                let Ok(sessions) = mics.Item(i).and_then(|d| d.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)) else { continue };
                let Ok(list) = sessions.GetSessionEnumerator() else { continue };
                for k in 0..list.GetCount().unwrap_or(0) {
                    let Ok(s) = list.GetSession(k).and_then(|s| s.cast::<IAudioSessionControl2>()) else { continue };
                    if s.GetState().ok() != Some(AudioSessionStateActive) || s.IsSystemSoundsSession() == S_OK {
                        continue;
                    }
                    if let Ok(pid) = s.GetProcessId() {
                        // CommaBird's own recording isn't a call app's.
                        if pid != 0 && pid != std::process::id() && !out.contains(&pid) {
                            out.push(pid);
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    /// Every process's program name and parent, by id.
    fn processes() -> HashMap<u32, (String, u32)> {
        let mut out = HashMap::new();
        unsafe {
            let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
            let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            let mut ok = Process32FirstW(snap, &mut e).is_ok();
            while ok {
                let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
                out.insert(e.th32ProcessID, (String::from_utf16_lossy(&e.szExeFile[..len]), e.th32ParentProcessID));
                ok = Process32NextW(snap, &mut e).is_ok();
            }
            let _ = CloseHandle(snap);
        }
        out
    }

    pub fn mic_users() -> Option<Vec<MicUser>> {
        let pids = match recording() {
            Ok(p) => p,
            Err(e) => {
                static SAID: AtomicBool = AtomicBool::new(false);
                if !SAID.swap(true, Ordering::Relaxed) {
                    crate::diag::log(&format!("call watch: couldn't list the mic's audio sessions: {e}"));
                }
                return None;
            }
        };
        if pids.is_empty() {
            return Some(Vec::new());
        }
        let all = processes();
        let mut out: Vec<MicUser> = Vec::new();
        for pid in pids {
            let Some(mut name) = all.get(&pid).map(|(n, _)| n.clone()) else { continue };
            // An app built on WebView2 (the new Teams, WhatsApp) records
            // through Edge's helper processes: name the app that started them.
            let mut at = pid;
            for _ in 0..6 {
                if !super::is_web_view(&name) {
                    break;
                }
                let Some(parent) = all.get(&at).map(|p| p.1) else { break };
                let Some((n, _)) = all.get(&parent) else { break };
                (name, at) = (n.clone(), parent);
            }
            let user = MicUser(name);
            if !out.contains(&user) {
                out.push(user);
            }
        }
        Some(out)
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::MicUser;

    extern "C" {
        fn commabird_mic_users(out: *mut u8, max: isize) -> isize;
    }

    pub fn mic_users() -> Option<Vec<MicUser>> {
        let mut buf = vec![0u8; 8192];
        let n = unsafe { commabird_mic_users(buf.as_mut_ptr(), buf.len() as isize) };
        if n < 0 {
            return None;
        }
        let text = String::from_utf8_lossy(&buf[..n as usize]).into_owned();
        Some(text.lines().filter(|l| !l.is_empty()).map(|l| MicUser(l.to_string())).collect())
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::MicUser;

    /// PulseAudio's (or PipeWire's) recording streams, by the program that opened them.
    pub fn mic_users() -> Option<Vec<MicUser>> {
        let out = std::process::Command::new("pactl").args(["list", "source-outputs"]).output().ok()?;
        if !out.status.success() {
            return None;
        }
        Some(super::pactl_programs(&String::from_utf8_lossy(&out.stdout)))
    }
}

/// Edge's web view helper (msedgewebview2.exe), which records for the app
/// that started it.
#[cfg_attr(not(windows), allow(dead_code))]
fn is_web_view(program: &str) -> bool {
    program.to_lowercase().contains("msedgewebview2")
}

/// The programs in `pactl list source-outputs`, skipping monitors of outputs
/// (CommaBird's own recording of the computer's sound is one).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn pactl_programs(text: &str) -> Vec<MicUser> {
    let mut out = Vec::new();
    for block in text.split("Source Output #").skip(1) {
        let field = |k: &str| {
            block.lines().find_map(|l| {
                let l = l.trim();
                l.strip_prefix(k).map(|v| v.trim_start_matches([' ', '=']).trim().trim_matches('"').to_string())
            })
        };
        if field("Source:").is_some_and(|s| s.contains("monitor")) {
            continue;
        }
        if let Some(p) = field("application.process.binary").or_else(|| field("application.name")) {
            out.push(MicUser(p));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(id: &str) -> Option<&'static str> {
        MicUser(id.into()).call_app()
    }

    #[test]
    fn call_apps_are_known_by_path_package_or_bundle() {
        assert_eq!(app(r"C:#Users#sample#AppData#Local#DiscordPTB#app-1.0.1130#DiscordPTB.exe"), Some("Discord"));
        assert_eq!(app(r"C:#Program Files#Zoom#bin#Zoom.exe"), Some("Zoom"));
        assert_eq!(app("MSTeams_8wekyb3d8bbwe"), Some("Teams"));
        assert_eq!(app("5319275A.WhatsAppDesktop_cv1g1gvanyjgm"), Some("WhatsApp"));
        assert_eq!(app("us.zoom.xos"), Some("Zoom"));
        assert_eq!(app("com.hnc.Discord"), Some("Discord"));
        assert_eq!(app("com.google.Chrome"), Some("Chrome"));
        assert_eq!(app("/usr/share/discord/Discord"), Some("Discord"));
    }

    #[test]
    fn other_apps_and_commabird_itself_are_not_calls() {
        assert_eq!(app(r"C:#Users#zoomer#AppData#Local#CommaBird#commabird.exe"), None);
        assert_eq!(app("app.commabird.source"), None);
        assert_eq!(app(r"C:#Program Files#OBS#bin#64bit#obs64.exe"), None);
        assert_eq!(app("com.apple.VoiceMemos"), None);
        // A folder named like a call app doesn't make the program one.
        assert_eq!(app(r"C:#Users#teams#Desktop#recorder.exe"), None);
    }

    #[test]
    fn programs_on_windows_are_known_by_their_file_name() {
        assert_eq!(app("DiscordPTB.exe"), Some("Discord"));
        assert_eq!(app("Discord.exe"), Some("Discord"));
        assert_eq!(app("Zoom.exe"), Some("Zoom"));
        assert_eq!(app("ms-teams.exe"), Some("Teams"));
        assert_eq!(app("chrome.exe"), Some("Chrome"));
        assert_eq!(app("msedge.exe"), Some("Edge"));
        assert_eq!(app("commabird.exe"), None);
        assert_eq!(app("obs64.exe"), None);
        assert!(is_web_view("msedgewebview2.exe"));
        assert!(!is_web_view("msedge.exe"));
    }

    #[test]
    fn pactl_streams_are_read_and_monitors_skipped() {
        let text = "Source Output #12\n\tDriver: protocol-native.c\n\tSource: 1\n\tProperties:\n\t\tapplication.name = \"Discord\"\n\t\tapplication.process.binary = \"Discord\"\n\nSource Output #13\n\tSource: alsa_output.pci.monitor\n\tProperties:\n\t\tapplication.process.binary = \"commabird\"\n";
        let users = pactl_programs(text);
        assert_eq!(users, vec![MicUser("Discord".into())]);
        assert_eq!(users[0].call_app(), Some("Discord"));
    }
}
