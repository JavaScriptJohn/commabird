//! "Mute while dictating" (an opt-in setting, off by default): the computer's
//! sound is muted while the hotkey records and put back as it was the moment
//! recording ends, so a video or music on the speakers can't drown you out.
//!
//! Only what CommaBird changed is put back: an output already muted stays muted.
//! What was changed is also written to a small file until it's undone, so a
//! crash mid-dictation can't leave the computer muted: the next start puts
//! it back (`restore_left_over`).
//!
//! - Mac: the default output's mute, or its volume taken to 0 on outputs
//!   without a mute (swift/SystemAudio.swift).
//! - Windows: the default output's mute (IAudioEndpointVolume).
//! - Linux: the default sink's mute through PulseAudio's pactl (PipeWire
//!   answers it too).

use serde::{Deserialize, Serialize};
use std::path::Path;

/// What CommaBird changed, to put back.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Silenced {
    /// The output `device` was muted (on a Mac its UID).
    Muted { device: String },
    /// A Mac output without a mute: its volume went from `volume` to 0.
    Volume { device: String, volume: f32 },
}

/// Mutes the computer's sound and remembers it in `marker`. `None` when it
/// was silent already (nothing to put back) or can't be muted here.
pub fn silence(marker: &Path) -> Option<Silenced> {
    match imp::silence() {
        Ok(Some(s)) => {
            if let Ok(json) = serde_json::to_vec(&s) {
                let _ = std::fs::write(marker, json);
            }
            crate::diag::log(&format!("muted the computer's sound while dictating ({s:?})"));
            Some(s)
        }
        Ok(None) => None,
        Err(e) => {
            crate::diag::log(&format!("couldn't mute the computer's sound: {e}"));
            None
        }
    }
}

/// Puts back what `silence` changed and forgets it.
pub fn restore(s: &Silenced, marker: &Path) {
    if let Err(e) = imp::restore(s) {
        crate::diag::log(&format!("couldn't put the computer's sound back: {e}"));
    }
    let _ = std::fs::remove_file(marker);
}

/// At start: puts back a mute that a crash left behind.
pub fn restore_left_over(marker: &Path) {
    let Ok(bytes) = std::fs::read(marker) else { return };
    match serde_json::from_slice::<Silenced>(&bytes) {
        Ok(s) => {
            crate::diag::log("putting back the computer's sound, left muted by a dictation that didn't finish");
            restore(&s, marker);
        }
        Err(_) => {
            let _ = std::fs::remove_file(marker);
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::Silenced;

    extern "C" {
        fn commabird_output_default() -> u32;
        fn commabird_output_muted(dev: u32) -> i32;
        fn commabird_output_set_muted(dev: u32, muted: bool) -> bool;
        fn commabird_output_volume(dev: u32) -> f32;
        fn commabird_output_set_volume(dev: u32, volume: f32) -> bool;
        fn commabird_output_uid(dev: u32, out: *mut u8, max: isize) -> isize;
        fn commabird_output_with_uid(uid: *const u8, len: isize) -> u32;
    }

    fn uid(dev: u32) -> Option<String> {
        let mut buf = vec![0u8; 512];
        let n = unsafe { commabird_output_uid(dev, buf.as_mut_ptr(), buf.len() as isize) }.max(0) as usize;
        (n > 0).then(|| String::from_utf8_lossy(&buf[..n]).into_owned())
    }

    fn with_uid(uid: &str) -> Option<u32> {
        Some(unsafe { commabird_output_with_uid(uid.as_ptr(), uid.len() as isize) }).filter(|d| *d != 0)
    }

    pub fn silence() -> Result<Option<Silenced>, String> {
        let dev = unsafe { commabird_output_default() };
        if dev == 0 {
            return Err("no output".into());
        }
        let device = uid(dev).ok_or("the output has no UID")?;
        match unsafe { commabird_output_muted(dev) } {
            1 => Ok(None),
            0 => {
                if unsafe { commabird_output_set_muted(dev, true) } {
                    Ok(Some(Silenced::Muted { device }))
                } else {
                    Err("the output refused to mute".into())
                }
            }
            _ => {
                let volume = unsafe { commabird_output_volume(dev) };
                if volume < 0.0 {
                    Err("this output has no mute or volume CommaBird can set".into())
                } else if volume == 0.0 {
                    Ok(None)
                } else if unsafe { commabird_output_set_volume(dev, 0.0) } {
                    Ok(Some(Silenced::Volume { device, volume }))
                } else {
                    Err("the output refused to turn down".into())
                }
            }
        }
    }

    pub fn restore(s: &Silenced) -> Result<(), String> {
        let ok = match s {
            Silenced::Muted { device } => with_uid(device).is_some_and(|d| unsafe { commabird_output_set_muted(d, false) }),
            Silenced::Volume { device, volume } => with_uid(device).is_some_and(|d| unsafe { commabird_output_set_volume(d, *volume) }),
        };
        if ok {
            Ok(())
        } else {
            Err("the output is gone or refused".into())
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::Silenced;
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
    use windows::Win32::Media::Audio::{eConsole, eRender, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator};
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED};

    fn enumerator() -> Result<IMMDeviceEnumerator, String> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|e| e.to_string())
        }
    }

    fn volume(d: &IMMDevice) -> Result<IAudioEndpointVolume, String> {
        unsafe { d.Activate(CLSCTX_ALL, None).map_err(|e| e.to_string()) }
    }

    pub fn silence() -> Result<Option<Silenced>, String> {
        unsafe {
            let d = enumerator()?.GetDefaultAudioEndpoint(eRender, eConsole).map_err(|e| e.to_string())?;
            let id = d.GetId().map_err(|e| e.to_string())?;
            let device = id.to_string().unwrap_or_default();
            CoTaskMemFree(Some(id.0 as *const _));
            let v = volume(&d)?;
            if v.GetMute().map_err(|e| e.to_string())?.as_bool() {
                return Ok(None);
            }
            v.SetMute(true, std::ptr::null()).map_err(|e| e.to_string())?;
            Ok(Some(Silenced::Muted { device }))
        }
    }

    pub fn restore(s: &Silenced) -> Result<(), String> {
        let Silenced::Muted { device } = s else { return Ok(()) };
        unsafe {
            let id = HSTRING::from(device.as_str());
            let d = enumerator()?.GetDevice(PCWSTR(id.as_ptr())).map_err(|e| e.to_string())?;
            volume(&d)?.SetMute(false, std::ptr::null()).map_err(|e| e.to_string())
        }
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::Silenced;
    use std::process::Command;

    fn pactl(args: &[&str]) -> Result<String, String> {
        let out = Command::new("pactl").args(args).output().map_err(|e| format!("pactl: {e}"))?;
        if !out.status.success() {
            return Err(format!("pactl {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()));
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    pub fn silence() -> Result<Option<Silenced>, String> {
        let device = pactl(&["get-default-sink"])?;
        // "Mute: yes" / "Mute: no"
        if pactl(&["get-sink-mute", &device])?.ends_with("yes") {
            return Ok(None);
        }
        pactl(&["set-sink-mute", &device, "1"])?;
        Ok(Some(Silenced::Muted { device }))
    }

    pub fn restore(s: &Silenced) -> Result<(), String> {
        let Silenced::Muted { device } = s else { return Ok(()) };
        pactl(&["set-sink-mute", device, "0"]).map(|_| ())
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
mod imp {
    use super::Silenced;

    pub fn silence() -> Result<Option<Silenced>, String> {
        Err("not on this system".into())
    }

    pub fn restore(_: &Silenced) -> Result<(), String> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_changed_survives_the_marker_file() {
        for s in [Silenced::Muted { device: "73".into() }, Silenced::Volume { device: "73".into(), volume: 0.4 }] {
            let json = serde_json::to_vec(&s).unwrap();
            assert_eq!(serde_json::from_slice::<Silenced>(&json).unwrap(), s);
        }
    }
}
