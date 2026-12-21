//! The computer's own sound: what plays through the speakers or headphones,
//! which on a call is the other side's voice. Recorded next to the mic so a
//! call's transcript can say who said what, with no bot joining the call.
//!
//! - Windows: WASAPI loopback, in shared mode so the call app's own audio is
//!   untouched, on every output that's on, summed on one clock: call apps
//!   often play somewhere other than the Windows default (Discord set to the
//!   headset while the default is the speakers). Routing apps' virtual
//!   outputs (Sonar, Voicemod) are skipped when a real output is there, since
//!   their sound reaches it anyway. Outputs that come and go are followed.
//! - Linux: the default output's monitor through PulseAudio, which PipeWire
//!   also answers (pipewire-pulse). The monitor streams continuously once
//!   it has started, about a second in.
//! - Mac: a Core Audio process tap of every app but CommaBird (macOS 14.2+,
//!   swift/SystemAudio.swift). The first call asks for System Audio
//!   Recording permission; a refusal is reported rather than recorded as
//!   silence. When the default output changes the tap starts again on it.
//!
//! The recorder hands out 16 kHz mono and keeps to the wall clock: Windows
//! sends nothing while nothing plays, so those gaps are filled with silence
//! and the track stays in step with the mic's.

use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;

/// The rate everything comes out at.
pub const RATE: u32 = 16_000;

pub struct SystemAudio {
    out: Arc<Mutex<Vec<f32>>>,
    level: Arc<AtomicU32>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

/// Whether the computer's sound can be heard right now without asking: on a
/// Mac only once System Audio Recording has been allowed, so dictating never
/// brings up the question in the middle of a sentence.
pub fn allowed() -> bool {
    #[cfg(target_os = "macos")]
    {
        imp::available() && imp::permitted()
    }
    #[cfg(not(target_os = "macos"))]
    {
        supported()
    }
}

/// Whether CommaBird may hear the computer's sound, for the settings screen:
/// "granted", "denied", "unknown" (a Mac that hasn't asked yet) or
/// "unsupported". Never asks.
pub fn permission() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        if !imp::available() {
            "unsupported"
        } else {
            match imp::permission() {
                0 => "granted",
                1 => "denied",
                _ => "unknown",
            }
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        if supported() {
            "granted"
        } else {
            "unsupported"
        }
    }
}

/// Whether this system can record its own sound at all.
pub fn supported() -> bool {
    #[cfg(target_os = "macos")]
    {
        imp::available()
    }
    #[cfg(not(target_os = "macos"))]
    {
        cfg!(any(windows, target_os = "linux"))
    }
}

impl SystemAudio {
    /// Starts recording the computer's sound, or says why it can't.
    pub fn start() -> Result<SystemAudio, String> {
        let out = Arc::new(Mutex::new(Vec::new()));
        let level = Arc::new(AtomicU32::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = imp::spawn(out.clone(), level.clone(), stop.clone())?;
        Ok(SystemAudio { out, level, stop, thread: Some(thread) })
    }

    /// Everything recorded since the last call (16 kHz mono).
    pub fn take(&self) -> Vec<f32> {
        std::mem::take(&mut *self.out.lock())
    }

    /// The latest level, 0..1.
    pub fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }

    /// Stops and returns what's left.
    pub fn finish(mut self) -> Vec<f32> {
        self.halt();
        self.take()
    }

    fn halt(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for SystemAudio {
    fn drop(&mut self) {
        self.halt();
    }
}

/// Silence to add so the track keeps up with the clock: `due` samples should
/// exist by now, `made` do, and `coming` are about to be added. Gaps under a
/// quarter second are normal buffering and left alone; longer ones are filled
/// to within 50 ms of the clock.
#[cfg_attr(not(any(windows, target_os = "linux", target_os = "macos")), allow(dead_code))]
fn catch_up(due: u64, made: u64, coming: u64) -> u64 {
    let have = made + coming;
    if due > have + RATE as u64 / 4 {
        due - have - RATE as u64 / 20
    } else {
        0
    }
}

/// Routing apps' virtual outputs (SteelSeries Sonar, Voicemod, VoiceMeeter,
/// VB-Cable) pass their sound on to a real output, so hearing both would put
/// every word on the track twice.
#[cfg_attr(not(windows), allow(dead_code))]
fn routes_elsewhere(name: &str) -> bool {
    let n = name.to_lowercase();
    ["sonar -", "voicemod", "voicemeeter", "vb-audio", "cable input", "virtual"].iter().any(|k| n.contains(k))
}

/// Several outputs' sound summed on one clock. Each output adds its samples
/// at its own position (samples since the start); everything before the
/// slowest output's position is final and is handed out.
#[cfg_attr(not(windows), allow(dead_code))]
struct Timeline {
    /// Position of `mix[0]`.
    base: u64,
    mix: std::collections::VecDeque<f32>,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl Timeline {
    fn new() -> Self {
        Timeline { base: 0, mix: std::collections::VecDeque::new() }
    }

    /// Adds `s` from position `at` on. What lands before the part already
    /// handed out is dropped.
    fn add(&mut self, at: u64, s: &[f32]) {
        let skip = self.base.saturating_sub(at) as usize;
        if skip >= s.len() {
            return;
        }
        let start = (at + skip as u64 - self.base) as usize;
        let need = start + s.len() - skip;
        if self.mix.len() < need {
            self.mix.resize(need, 0.0);
        }
        for (i, v) in s[skip..].iter().enumerate() {
            self.mix[start + i] += v;
        }
    }

    /// Everything before position `upto`, silence where nothing was added.
    fn take(&mut self, upto: u64) -> Vec<f32> {
        if upto <= self.base {
            return Vec::new();
        }
        let n = (upto - self.base) as usize;
        if self.mix.len() < n {
            self.mix.resize(n, 0.0);
        }
        self.base = upto;
        self.mix.drain(..n).map(|v| v.clamp(-1.0, 1.0)).collect()
    }
}

#[cfg(windows)]
mod imp {
    use super::{catch_up, routes_elsewhere, Timeline, RATE};
    use crate::callaudio::{rms, Resampler};
    use parking_lot::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::Arc;
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::PROPERTYKEY;
    use windows::Win32::Media::Audio::{
        eRender, IAudioCaptureClient, IAudioClient, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
        AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, DEVICE_STATE_ACTIVE,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ};

    /// PKEY_Device_FriendlyName ("Headphones (USB Audio)").
    const FRIENDLY_NAME: PROPERTYKEY =
        PROPERTYKEY { fmtid: windows::core::GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0), pid: 14 };

    #[derive(Clone, Copy)]
    enum Fmt {
        F32,
        I16,
        I24,
        I32,
    }

    struct Open {
        client: IAudioClient,
        capture: IAudioCaptureClient,
        rate: u32,
        channels: usize,
        fmt: Fmt,
        name: String,
    }

    impl Drop for Open {
        fn drop(&mut self) {
            unsafe {
                let _ = self.client.Stop();
            }
        }
    }

    fn device_id(d: &IMMDevice) -> Option<String> {
        unsafe {
            let p = d.GetId().ok()?;
            let s = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as *const _));
            s
        }
    }

    /// Every output that's plugged in and on: (id, name, device).
    fn outputs(e: &IMMDeviceEnumerator) -> Vec<(String, String, IMMDevice)> {
        let mut found = Vec::new();
        unsafe {
            let Ok(all) = e.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else { return found };
            for i in 0..all.GetCount().unwrap_or(0) {
                if let Ok(d) = all.Item(i) {
                    if let Some(id) = device_id(&d) {
                        found.push((id, friendly_name(&d), d));
                    }
                }
            }
        }
        found
    }

    fn friendly_name(d: &IMMDevice) -> String {
        unsafe {
            d.OpenPropertyStore(STGM_READ)
                .and_then(|p| p.GetValue(&FRIENDLY_NAME))
                .map(|v| v.to_string())
                .unwrap_or_else(|_| "an output".into())
        }
    }

    fn open(device: &IMMDevice, name: String) -> Result<Open, String> {
        unsafe {
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None).map_err(|e| format!("Couldn't open {name} ({e})."))?;
            let fp = client.GetMixFormat().map_err(|e| format!("Couldn't read {name}'s format ({e})."))?;
            let wf: WAVEFORMATEX = std::ptr::read_unaligned(fp);
            let (tag, bits) = (wf.wFormatTag, wf.wBitsPerSample);
            let float = match tag {
                3 => true,
                0xFFFE => {
                    let ext: WAVEFORMATEXTENSIBLE = std::ptr::read_unaligned(fp as *const WAVEFORMATEXTENSIBLE);
                    let sub = ext.SubFormat;
                    sub.data1 == 3
                }
                _ => false,
            };
            let fmt = match (float, bits) {
                (true, 32) => Some(Fmt::F32),
                (false, 16) => Some(Fmt::I16),
                (false, 24) => Some(Fmt::I24),
                (false, 32) => Some(Fmt::I32),
                _ => None,
            };
            // 200 ms of buffer: the reader drains it every 10 ms.
            let init = client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, 2_000_000, 0, fp, None);
            CoTaskMemFree(Some(fp as *const _));
            let fmt = fmt.ok_or_else(|| format!("{name} uses a sound format CommaBird can't read ({bits}-bit)."))?;
            init.map_err(|e| format!("Couldn't listen to {name} ({e})."))?;
            let capture: IAudioCaptureClient = client.GetService().map_err(|e| format!("Couldn't listen to {name} ({e})."))?;
            client.Start().map_err(|e| format!("Couldn't listen to {name} ({e})."))?;
            Ok(Open { client, capture, rate: wf.nSamplesPerSec, channels: wf.nChannels.max(1) as usize, fmt, name })
        }
    }

    /// One packet as mono samples at the device's rate.
    unsafe fn mono(data: *const u8, frames: usize, channels: usize, fmt: Fmt) -> Vec<f32> {
        let n = frames * channels;
        let mut out = Vec::with_capacity(frames);
        let sample = |i: usize| -> f32 {
            match fmt {
                Fmt::F32 => std::ptr::read_unaligned((data as *const f32).add(i)),
                Fmt::I16 => std::ptr::read_unaligned((data as *const i16).add(i)) as f32 / 32768.0,
                Fmt::I32 => std::ptr::read_unaligned((data as *const i32).add(i)) as f32 / 2_147_483_648.0,
                Fmt::I24 => {
                    let p = data.add(i * 3);
                    let v = i32::from_le_bytes([0, *p, *p.add(1), *p.add(2)]) >> 8;
                    v as f32 / 8_388_608.0
                }
            }
        };
        let mut i = 0;
        while i < n {
            let mut acc = 0.0;
            for c in 0..channels {
                acc += sample(i + c);
            }
            out.push(acc / channels as f32);
            i += channels;
        }
        out
    }

    /// One output being listened to. Every output that's on is heard and
    /// they're summed, because call apps often play somewhere other than the
    /// Windows default: Discord set to the headset while the default is the
    /// speakers, or Teams on the "communication device".
    struct Source {
        id: String,
        open: Open,
        resampler: Resampler,
        /// Where its next sample goes, in samples since the start.
        pos: u64,
    }

    pub fn spawn(out: Arc<Mutex<Vec<f32>>>, level: Arc<AtomicU32>, stop: Arc<AtomicBool>) -> Result<JoinHandle<()>, String> {
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let t = std::thread::Builder::new()
            .name("commabird-system-audio".into())
            .spawn(move || {
                unsafe {
                    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                }
                let e: IMMDeviceEnumerator = match unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) } {
                    Ok(e) => e,
                    Err(err) => {
                        let _ = ready_tx.send(Err(format!("Windows audio isn't available ({err}).")));
                        return;
                    }
                };
                let start = Instant::now();
                let due = || (start.elapsed().as_secs_f64() * RATE as f64) as u64;
                let mut sources: Vec<Source> = Vec::new();
                let mut failed: Vec<(String, String)> = Vec::new();
                let mut timeline = Timeline::new();
                let mut ready = Some(ready_tx);
                let mut last_check: Option<Instant> = None;
                let mut recent: Vec<f32> = Vec::new();
                let mut heard = 0f32;
                while !stop.load(Ordering::Relaxed) {
                    // Follow outputs as they come and go (headphones plugged
                    // in mid-call), and reopen one that stopped answering.
                    if last_check.is_none_or(|t| t.elapsed() >= Duration::from_secs(2)) {
                        last_check = Some(Instant::now());
                        let mut found = outputs(&e);
                        if found.iter().any(|(_, name, _)| !routes_elsewhere(name)) {
                            found.retain(|(_, name, _)| !routes_elsewhere(name));
                        }
                        sources.retain(|s| {
                            let keep = found.iter().any(|(id, _, _)| id == &s.id);
                            if !keep {
                                crate::diag::log(&format!("call recording: {} went away", s.open.name));
                            }
                            keep
                        });
                        for (id, name, d) in found {
                            if sources.iter().any(|s| s.id == id) {
                                continue;
                            }
                            match open(&d, name.clone()) {
                                Ok(o) => {
                                    crate::diag::log(&format!("call recording: hearing {} ({} Hz, {} channels)", o.name, o.rate, o.channels));
                                    failed.retain(|(f, _)| f != &id);
                                    sources.push(Source { id, resampler: Resampler::new(o.rate, RATE), open: o, pos: due() });
                                }
                                Err(err) => {
                                    if !failed.iter().any(|(f, e)| f == &id && e == &err) {
                                        crate::diag::log(&format!("call recording: {err}"));
                                        failed.retain(|(f, _)| f != &id);
                                        failed.push((id, err));
                                    }
                                }
                            }
                        }
                        if let Some(tx) = ready.take() {
                            if sources.is_empty() {
                                let err = failed.first().map(|(_, e)| e.clone()).unwrap_or_else(|| "No speakers or headphones are connected.".into());
                                let _ = tx.send(Err(err));
                                return;
                            }
                            let _ = tx.send(Ok(()));
                        }
                    }
                    let mut lost: Vec<String> = Vec::new();
                    for s in sources.iter_mut() {
                        let o = &s.open;
                        loop {
                            let size = match unsafe { o.capture.GetNextPacketSize() } {
                                Ok(size) => size,
                                Err(_) => {
                                    lost.push(s.id.clone());
                                    break;
                                }
                            };
                            if size == 0 {
                                break;
                            }
                            let mut data: *mut u8 = std::ptr::null_mut();
                            let (mut frames, mut flags) = (0u32, 0u32);
                            if unsafe { o.capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None) }.is_err() {
                                lost.push(s.id.clone());
                                break;
                            }
                            let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null();
                            let m = if silent { vec![0.0; frames as usize] } else { unsafe { mono(data, frames as usize, o.channels, o.fmt) } };
                            unsafe {
                                let _ = o.capture.ReleaseBuffer(frames);
                            }
                            let s16 = s.resampler.push(&m);
                            s.pos += catch_up(due(), s.pos, s16.len() as u64);
                            timeline.add(s.pos, &s16);
                            s.pos += s16.len() as u64;
                        }
                        // Nothing playing there: Windows sends nothing, so the
                        // position moves up with the clock instead.
                        s.pos += catch_up(due(), s.pos, 0);
                    }
                    if !lost.is_empty() {
                        sources.retain(|s| {
                            let gone = lost.contains(&s.id);
                            if gone {
                                crate::diag::log(&format!("call recording: lost {}, reopening", s.open.name));
                            }
                            !gone
                        });
                        last_check = None;
                    }
                    // Hand out what no output can add to any more.
                    let upto = sources.iter().map(|s| s.pos).min().unwrap_or_else(|| due().saturating_sub(RATE as u64 / 20));
                    let chunk = timeline.take(upto);
                    if !chunk.is_empty() {
                        recent.extend_from_slice(&chunk);
                        out.lock().extend(chunk);
                    }
                    if recent.len() >= RATE as usize / 10 {
                        let l = rms(&recent);
                        heard = heard.max(l);
                        level.store(l.min(1.0).to_bits(), Ordering::Relaxed);
                        recent.clear();
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                let end = sources.iter().map(|s| s.pos).max().unwrap_or(0);
                out.lock().extend(timeline.take(end));
                if heard == 0.0 {
                    crate::diag::log("call recording: the computer's sound was silent the whole time");
                }
            })
            .map_err(|e| e.to_string())?;
        match ready_rx.recv_timeout(std::time::Duration::from_secs(5)) {
            Ok(Ok(())) => Ok(t),
            Ok(Err(e)) => Err(e),
            Err(_) => Err("The speakers didn't respond.".into()),
        }
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::{catch_up, RATE};
    use crate::callaudio::rms;
    use libpulse_binding::def::BufferAttr;
    use libpulse_binding::sample::{Format, Spec};
    use libpulse_binding::stream::Direction;
    use libpulse_simple_binding::Simple;
    use parking_lot::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::Arc;
    use std::thread::JoinHandle;
    use std::time::Instant;

    /// 100 ms at 16 kHz.
    const BLOCK: usize = RATE as usize / 10;

    fn connect() -> Result<Simple, String> {
        let spec = Spec { format: Format::F32le, channels: 1, rate: RATE };
        // Small fragments, so a stop is noticed within 100 ms.
        let attr = BufferAttr { maxlength: u32::MAX, tlength: u32::MAX, prebuf: u32::MAX, minreq: u32::MAX, fragsize: (BLOCK * 4) as u32 };
        Simple::new(None, "CommaBird", Direction::Record, Some("@DEFAULT_MONITOR@"), "Call recording", &spec, None, Some(&attr))
            .map_err(|e| format!("Couldn't listen to the computer's sound ({}).", e.to_string().unwrap_or_else(|| "PulseAudio isn't running".into())))
    }

    pub fn spawn(out: Arc<Mutex<Vec<f32>>>, level: Arc<AtomicU32>, stop: Arc<AtomicBool>) -> Result<JoinHandle<()>, String> {
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let t = std::thread::Builder::new()
            .name("commabird-system-audio".into())
            .spawn(move || {
                // The monitor takes about a second to send its first block;
                // that second is silence on the track, so it lines up with the mic.
                let start = Instant::now();
                let mut made: u64 = 0;
                let s = match connect() {
                    Ok(s) => {
                        let _ = ready_tx.send(Ok(()));
                        s
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                let mut bytes = vec![0u8; BLOCK * 4];
                while !stop.load(Ordering::Relaxed) {
                    if s.read(&mut bytes).is_err() {
                        crate::diag::log("call recording: the computer's sound stopped");
                        break;
                    }
                    let block: Vec<f32> = bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
                    level.store(rms(&block).min(1.0).to_bits(), Ordering::Relaxed);
                    let due = (start.elapsed().as_secs_f64() * RATE as f64) as u64;
                    let pad = catch_up(due, made, block.len() as u64);
                    let mut buf = out.lock();
                    buf.extend(std::iter::repeat(0.0).take(pad as usize));
                    made += pad + block.len() as u64;
                    buf.extend(block);
                }
            })
            .map_err(|e| e.to_string())?;
        match ready_rx.recv_timeout(std::time::Duration::from_secs(5)) {
            Ok(Ok(())) => Ok(t),
            Ok(Err(e)) => Err(e),
            Err(_) => Err("The computer's sound didn't respond.".into()),
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::{catch_up, RATE};
    use crate::callaudio::{rms, Resampler};
    use parking_lot::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
    use std::sync::Arc;
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};

    extern "C" {
        fn commabird_tap_available() -> bool;
        fn commabird_tap_permission() -> i32;
        fn commabird_tap_start() -> i32;
        fn commabird_tap_rate() -> f64;
        fn commabird_tap_read(out: *mut f32, max: isize) -> isize;
        fn commabird_tap_output_changed() -> bool;
        fn commabird_tap_stop();
    }

    pub fn available() -> bool {
        unsafe { commabird_tap_available() }
    }

    pub fn permitted() -> bool {
        permission() == 0
    }

    /// 0 allowed, 1 refused, 2 not asked yet or unknown.
    pub fn permission() -> i32 {
        unsafe { commabird_tap_permission() }
    }

    /// The Mac has one tap, shared by whoever started it last (a dictation,
    /// then a call). Each start takes a new number; a recorder whose number
    /// is no longer the latest leaves the tap alone, so stopping it doesn't
    /// stop the newer one and it doesn't take the newer one's sound.
    static LATEST: AtomicU64 = AtomicU64::new(0);

    const REFUSED: &str = "CommaBird isn't allowed to hear this Mac's sound, so this call records your mic only. Turn CommaBird on in System Settings > Privacy & Security > Screen & System Audio Recording (under System Audio Recording Only), then start again.";

    /// Starts the tap; its rate, and its number (see LATEST).
    fn start() -> Result<(u32, u64), String> {
        if unsafe { commabird_tap_permission() } == 1 {
            return Err(REFUSED.into());
        }
        match unsafe { commabird_tap_start() } {
            0 => Ok((unsafe { commabird_tap_rate() }.round().max(8_000.0) as u32, LATEST.fetch_add(1, Ordering::SeqCst) + 1)),
            -1 => Err("No speakers or headphones are connected.".into()),
            -10 => Err("Recording the Mac's sound needs macOS 14.2 or later.".into()),
            code => Err(format!("Couldn't listen to the Mac's sound (Core Audio error {code}).")),
        }
    }

    pub fn spawn(out: Arc<Mutex<Vec<f32>>>, level: Arc<AtomicU32>, stop: Arc<AtomicBool>) -> Result<JoinHandle<()>, String> {
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let t = std::thread::Builder::new()
            .name("commabird-system-audio".into())
            .spawn(move || {
                let start_clock = Instant::now();
                let (mut rate, mut mine) = match start() {
                    Ok(r) => {
                        let _ = ready_tx.send(Ok(()));
                        r
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                crate::diag::log(&format!("call recording: Mac sound tap running at {rate} Hz"));
                let mut running = true;
                let mut resampler = Resampler::new(rate, RATE);
                let mut made: u64 = 0;
                let mut buf = vec![0.0f32; 48_000];
                let mut recent: Vec<f32> = Vec::new();
                let mut last_check = Instant::now();
                let mut refused_checked = false;
                while !stop.load(Ordering::Relaxed) {
                    if LATEST.load(Ordering::SeqCst) != mine {
                        crate::diag::log("system audio: the tap was taken over by a newer recording");
                        break;
                    }
                    if last_check.elapsed() >= Duration::from_secs(1) {
                        last_check = Instant::now();
                        // Asked for the first time just now: if the answer was
                        // no, the tap only ever hears silence (the transcript
                        // then has no Them lines and reads as one-sided).
                        if !refused_checked && start_clock.elapsed() >= Duration::from_secs(10) {
                            refused_checked = true;
                            if unsafe { commabird_tap_permission() } == 1 {
                                crate::diag::log("call recording: System Audio Recording was refused");
                            }
                        }
                        if !running || unsafe { commabird_tap_output_changed() } {
                            unsafe { commabird_tap_stop() };
                            running = false;
                            match start() {
                                Ok((r, n)) => {
                                    crate::diag::log(&format!("call recording: output changed, tap now at {r} Hz"));
                                    rate = r;
                                    mine = n;
                                    resampler = Resampler::new(rate, RATE);
                                    running = true;
                                }
                                Err(e) => crate::diag::log(&format!("call recording: couldn't restart the tap: {e}")),
                            }
                        }
                    }
                    let n = unsafe { commabird_tap_read(buf.as_mut_ptr(), buf.len() as isize) }.max(0) as usize;
                    let s16 = if n > 0 { resampler.push(&buf[..n]) } else { Vec::new() };
                    let due = (start_clock.elapsed().as_secs_f64() * RATE as f64) as u64;
                    let pad = catch_up(due, made, s16.len() as u64);
                    {
                        let mut o = out.lock();
                        if pad > 0 {
                            o.extend(std::iter::repeat(0.0).take(pad as usize));
                            recent.extend(std::iter::repeat(0.0).take(pad as usize));
                        }
                        made += pad + s16.len() as u64;
                        recent.extend_from_slice(&s16);
                        o.extend(s16);
                    }
                    if recent.len() >= RATE as usize / 10 {
                        level.store(rms(&recent).min(1.0).to_bits(), Ordering::Relaxed);
                        recent.clear();
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                if LATEST.load(Ordering::SeqCst) == mine {
                    unsafe { commabird_tap_stop() };
                }
            })
            .map_err(|e| e.to_string())?;
        match ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(())) => Ok(t),
            Ok(Err(e)) => Err(e),
            Err(_) => Err("The Mac's sound didn't respond.".into()),
        }
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
mod imp {
    use parking_lot::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicU32};
    use std::sync::Arc;
    use std::thread::JoinHandle;

    pub fn spawn(_out: Arc<Mutex<Vec<f32>>>, _level: Arc<AtomicU32>, _stop: Arc<AtomicBool>) -> Result<JoinHandle<()>, String> {
        Err("Recording the computer's sound isn't available on this system yet.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_gaps_are_buffering_long_ones_are_silence() {
        assert_eq!(catch_up(16_000, 15_000, 500), 0);
        assert_eq!(catch_up(16_000, 8_000, 0), 8_000 - 800);
        // Already ahead of the clock: nothing to add.
        assert_eq!(catch_up(16_000, 17_000, 100), 0);
    }

    #[test]
    fn routing_apps_outputs_are_recognised() {
        assert!(routes_elsewhere("SteelSeries Sonar - Chat"));
        assert!(routes_elsewhere("Line (Voicemod Virtual Audio Device (WDM))"));
        assert!(routes_elsewhere("CABLE Input (VB-Audio Virtual Cable)"));
        assert!(!routes_elsewhere("Headphones (Arctis Nova Pro Omni)"));
        assert!(!routes_elsewhere("Speakers (Razer Leviathan V2)"));
    }

    #[test]
    fn two_outputs_are_summed_in_step() {
        let mut t = Timeline::new();
        t.add(0, &[0.1, 0.1, 0.1, 0.1]);
        // The second output starts two samples in.
        t.add(2, &[0.2, 0.2, 0.2]);
        assert_eq!(t.take(3), vec![0.1, 0.1, 0.3_f32]);
        // Late samples for the part already handed out are dropped.
        t.add(1, &[9.0, 9.0, 0.5]);
        let rest = t.take(6);
        assert_eq!(rest.len(), 3);
        assert!((rest[0] - 0.8).abs() < 1e-6 && (rest[1] - 0.2).abs() < 1e-6 && rest[2] == 0.0);
        // Loud sums are kept within range.
        t.add(6, &[0.9]);
        t.add(6, &[0.9]);
        assert_eq!(t.take(7), vec![1.0]);
    }
}
