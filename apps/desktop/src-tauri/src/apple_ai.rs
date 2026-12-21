//! Apple's on-device models (macOS 26+): Apple Intelligence for cleanup and
//! Apple's speech engine for speech to text. No key, nothing leaves the Mac. The model itself is reached through the
//! small Swift library in swift/AppleAI.swift.

use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum Status {
    Ready,
    /// Windows, or macOS older than 26.
    Unsupported,
    /// An Intel Mac, or one Apple Intelligence doesn't run on.
    NotEligible,
    /// Apple Intelligence is switched off in System Settings.
    TurnedOff,
    /// macOS is still downloading the model.
    Downloading,
    Unavailable,
}

#[cfg(target_os = "macos")]
mod ffi {
    use std::ffi::{c_char, c_int};
    extern "C" {
        pub fn commabird_fm_status() -> c_int;
        pub fn commabird_fm_prewarm();
        pub fn commabird_fm_respond(instructions: *const c_char, prompt: *const c_char, temperature: f64, ok: *mut c_int) -> *mut c_char;
        pub fn commabird_fm_free(s: *mut c_char);
    }
}

#[cfg(target_os = "macos")]
pub fn status() -> Status {
    match unsafe { ffi::commabird_fm_status() } {
        0 => Status::Ready,
        1 => Status::Unsupported,
        2 => Status::NotEligible,
        3 => Status::TurnedOff,
        4 => Status::Downloading,
        _ => Status::Unavailable,
    }
}

#[cfg(not(target_os = "macos"))]
pub fn status() -> Status {
    Status::Unsupported
}

/// What to tell the user when the model can't be used, or `None` when it can.
pub fn problem() -> Option<&'static str> {
    match status() {
        Status::Ready => None,
        Status::Unsupported => Some("Apple Intelligence needs macOS 26 or later on an Apple silicon Mac."),
        Status::NotEligible => Some("This Mac can't run Apple Intelligence."),
        Status::TurnedOff => Some("Turn on Apple Intelligence in System Settings to use it for cleanup."),
        Status::Downloading => Some("macOS is still downloading Apple Intelligence. Try again soon."),
        Status::Unavailable => Some("Apple Intelligence isn't available right now."),
    }
}

/// Loads the model while the user is still talking.
pub fn prewarm() {
    #[cfg(target_os = "macos")]
    std::thread::spawn(|| unsafe { ffi::commabird_fm_prewarm() });
}

/// One instructions + prompt turn, run off the async threads.
pub async fn respond(instructions: &str, prompt: &str, temperature: f32) -> Result<String, String> {
    if let Some(p) = problem() {
        return Err(p.to_string());
    }
    let (i, p) = (clean(instructions), clean(prompt));
    tauri::async_runtime::spawn_blocking(move || blocking(&i, &p, temperature as f64))
        .await
        .map_err(|e| e.to_string())?
}

/// C strings can't hold NUL bytes.
fn clean(s: &str) -> String {
    s.replace('\0', "")
}

#[cfg(target_os = "macos")]
fn blocking(instructions: &str, prompt: &str, temperature: f64) -> Result<String, String> {
    use std::ffi::{CStr, CString};
    let i = CString::new(instructions).map_err(|e| e.to_string())?;
    let p = CString::new(prompt).map_err(|e| e.to_string())?;
    let mut ok = 0;
    unsafe {
        let out = ffi::commabird_fm_respond(i.as_ptr(), p.as_ptr(), temperature, &mut ok);
        if out.is_null() {
            return Err("Apple Intelligence returned nothing.".into());
        }
        let text = CStr::from_ptr(out).to_string_lossy().into_owned();
        ffi::commabird_fm_free(out);
        if ok == 1 {
            Ok(text)
        } else {
            Err(text)
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn blocking(_: &str, _: &str, _: f64) -> Result<String, String> {
    Err("Apple Intelligence is only on Mac.".into())
}

// ---- speech to text ------------------------------------------------------------

#[cfg(target_os = "macos")]
mod sa {
    use std::ffi::{c_char, c_int};
    extern "C" {
        pub fn commabird_sa_status(language: *const c_char) -> c_int;
        pub fn commabird_sa_prepare(language: *const c_char) -> c_int;
        pub fn commabird_sa_transcribe(path: *const c_char, language: *const c_char, ok: *mut c_int) -> *mut c_char;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum SpeechStatus {
    Ready,
    /// Windows, or macOS older than 26.
    Unsupported,
    /// Apple's engine doesn't know this language.
    Language,
    /// macOS needs to download the language's model first.
    NeedsDownload,
}

#[cfg(target_os = "macos")]
fn c(s: &str) -> std::ffi::CString {
    std::ffi::CString::new(s.replace('\0', "")).unwrap_or_default()
}

#[cfg(target_os = "macos")]
pub fn speech_status(language: &str) -> SpeechStatus {
    let l = c(language);
    match unsafe { sa::commabird_sa_status(l.as_ptr()) } {
        0 => SpeechStatus::Ready,
        2 => SpeechStatus::Language,
        3 => SpeechStatus::NeedsDownload,
        _ => SpeechStatus::Unsupported,
    }
}

#[cfg(not(target_os = "macos"))]
pub fn speech_status(_: &str) -> SpeechStatus {
    SpeechStatus::Unsupported
}

/// Downloads the language's speech model if macOS doesn't have it yet.
pub async fn speech_prepare(language: String) -> bool {
    #[cfg(target_os = "macos")]
    {
        tauri::async_runtime::spawn_blocking(move || {
            let l = c(&language);
            unsafe { sa::commabird_sa_prepare(l.as_ptr()) == 1 }
        })
        .await
        .unwrap_or(false)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = language;
        false
    }
}

/// Transcribes a WAV on this Mac with Apple's speech engine.
pub async fn transcribe(wav: Vec<u8>, language: String) -> Result<String, String> {
    #[cfg(target_os = "macos")]
    {
        tauri::async_runtime::spawn_blocking(move || {
            use std::ffi::CStr;
            let path = std::env::temp_dir().join(format!("commabird-apple-{}.wav", uuid::Uuid::new_v4()));
            std::fs::write(&path, &wav).map_err(|e| e.to_string())?;
            let (p, l) = (c(&path.to_string_lossy()), c(&language));
            let mut ok = 0;
            let result = unsafe {
                let out = sa::commabird_sa_transcribe(p.as_ptr(), l.as_ptr(), &mut ok);
                if out.is_null() {
                    Err("Apple's speech engine returned nothing.".to_string())
                } else {
                    let text = CStr::from_ptr(out).to_string_lossy().into_owned();
                    ffi::commabird_fm_free(out);
                    if ok == 1 { Ok(text) } else { Err(text) }
                }
            };
            let _ = std::fs::remove_file(&path);
            result
        })
        .await
        .map_err(|e| e.to_string())?
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (wav, language);
        Err("Apple's speech engine is only on Mac.".into())
    }
}
