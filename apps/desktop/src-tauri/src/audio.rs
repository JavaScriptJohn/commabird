//! Microphone capture. The cpal stream lives on its own thread (streams are
//! not `Send` on every platform); samples are downmixed to mono as they
//! arrive and resampled to 16 kHz when recording stops, which keeps uploads
//! small and fast.
//!
//! For dictation the mic can also be cleaned as it records: made 16 kHz with
//! the computer's own sound (a video on the speakers) taken out, see
//! `start_without_speakers`.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SizedSample};
use parking_lot::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::sync::Arc;

pub use crate::dsp::{find_pause, resample, to_wav};

static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub struct Recording {
    id: u64,
    stop_tx: mpsc::Sender<()>,
    done_rx: mpsc::Receiver<()>,
    samples: Arc<Mutex<Vec<f32>>>,
    rate: u32,
    /// Latest RMS level, 0..1, stored as f32 bits.
    level: Arc<AtomicU32>,
    peak: Arc<AtomicU32>,
    cleaner: Option<Cleaner>,
}

/// The thread that cleans the mic as it records (start_without_speakers).
struct Cleaner {
    stop: Arc<std::sync::atomic::AtomicBool>,
    /// Wakes the cleaner at once (it otherwise looks every CLEAN_EVERY).
    wake: mpsc::Sender<()>,
    done: mpsc::Receiver<()>,
}

impl Drop for Cleaner {
    /// A recording dropped without `finish` still stops its cleaner.
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.wake.send(());
    }
}

pub struct Captured {
    pub wav: Vec<u8>,
    /// Mono samples at `rate`, so the caller can transcribe just the tail.
    pub raw: Vec<f32>,
    pub rate: u32,
    pub duration_ms: u64,
    /// Highest short-window RMS seen; tells silence apart from speech.
    pub peak_level: f32,
}

/// Linux: ALSA lists every way to open every sound card (hw:, plughw:,
/// dsnoop:...), none of it named for people. The system default goes through
/// the sound server (PipeWire or PulseAudio), whose own settings pick the mic,
/// so that is the only choice offered.
pub fn list_inputs() -> Vec<String> {
    if cfg!(target_os = "linux") {
        return Vec::new();
    }
    let host = cpal::default_host();
    host.input_devices()
        .map(|it| it.filter_map(|d| d.name().ok()).collect())
        .unwrap_or_default()
}

pub fn default_input() -> Option<String> {
    if cfg!(target_os = "linux") {
        return None;
    }
    cpal::default_host().default_input_device().and_then(|d| d.name().ok())
}

fn pick_device(name: &str) -> Option<cpal::Device> {
    let host = cpal::default_host();
    if !name.is_empty() {
        if let Ok(mut it) = host.input_devices() {
            if let Some(d) = it.find(|d| d.name().map(|n| n == name).unwrap_or(false)) {
                return Some(d);
            }
        }
    }
    host.default_input_device()
}

/// What a recording keeps of the mic.
#[derive(Clone, Copy, PartialEq)]
enum Keep {
    /// Every sample, as it is (calls).
    Raw,
    /// Every sample, cleaned to 16 kHz (dictation).
    Cleaned,
    /// Only the level, for a meter: nothing piles up however long it runs.
    Level,
}

impl Recording {
    pub fn start(mic: &str) -> Result<Recording, String> {
        Self::open(mic, Keep::Raw, false)
    }

    /// Opens the mic for its level only (the settings' mic check): no audio
    /// is kept, so a check left open for hours costs no memory.
    pub fn level_only(mic: &str) -> Result<Recording, String> {
        Self::open(mic, Keep::Level, false)
    }

    /// Records the mic with the computer's own sound taken out where it can
    /// be heard (`hear_computer`): what comes out is 16 kHz, so `rate()`,
    /// `samples_from` and `finish` give the cleaned audio. The level meter
    /// still shows the mic as it is.
    pub fn start_without_speakers(mic: &str, hear_computer: bool) -> Result<Recording, String> {
        Self::open(mic, Keep::Cleaned, hear_computer)
    }

    fn open(mic: &str, keep: Keep, hear_computer: bool) -> Result<Recording, String> {
        let clean = keep == Keep::Cleaned;
        // A minute of cleaned (16 kHz) dictation before the buffer has to
        // grow; a call hands its audio on every quarter second.
        let room = match keep {
            Keep::Cleaned => crate::dsp::TARGET_RATE as usize * 60,
            Keep::Raw => 48_000,
            Keep::Level => 0,
        };
        let samples = Arc::new(Mutex::new(Vec::<f32>::with_capacity(room)));
        // Cleaning: the mic's callback fills `raw`, the cleaner moves it on
        // into `samples`.
        let raw = clean.then(|| Arc::new(Mutex::new(Vec::<f32>::with_capacity(48_000))));
        let store = keep != Keep::Level;
        let level = Arc::new(AtomicU32::new(0));
        let peak = Arc::new(AtomicU32::new(0));
        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        let (done_tx, done_rx) = mpsc::channel::<()>();
        let meter = Meter { samples: raw.clone().unwrap_or_else(|| samples.clone()), store, level: level.clone(), peak: peak.clone() };
        let rate = open_mic(mic, meter, stop_rx, done_tx)?;
        let (cleaner, rate) = match raw {
            Some(raw) => (Some(spawn_cleaner(raw, samples.clone(), rate, hear_computer)?), crate::dsp::TARGET_RATE),
            None => (None, rate),
        };
        Ok(Recording { id: NEXT_ID.fetch_add(1, Ordering::Relaxed), stop_tx, done_rx, samples, rate, level, peak, cleaner })
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }

    pub fn finish(self) -> Captured {
        let _ = self.stop_tx.send(());
        let _ = self.done_rx.recv_timeout(std::time::Duration::from_millis(800));
        if let Some(c) = &self.cleaner {
            c.stop.store(true, Ordering::SeqCst);
            let _ = c.wake.send(());
            let _ = c.done.recv_timeout(std::time::Duration::from_secs(2));
        }
        let raw = std::mem::take(&mut *self.samples.lock());
        let duration_ms = (raw.len() as u64 * 1000) / self.rate.max(1) as u64;
        let wav = to_wav(&raw, self.rate);
        Captured { wav, raw, rate: self.rate, duration_ms, peak_level: f32::from_bits(self.peak.load(Ordering::Relaxed)) }
    }

    /// Samples recorded so far.
    #[allow(dead_code)]
    pub fn len(&self) -> usize {
        self.samples.lock().len()
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// Takes everything recorded so far, leaving the buffer empty (long
    /// recordings hand off audio as they go instead of holding it all).
    pub fn take_samples(&self) -> Vec<f32> {
        // The mic's callback gets a buffer with room already made (outside
        // the lock), so it never has to grow one while the audio waits.
        let room = self.rate as usize / 2;
        let fresh = Vec::with_capacity(room);
        std::mem::replace(&mut *self.samples.lock(), fresh)
    }

    /// Copies the samples recorded from `from` onwards (mono, at `rate()`).
    pub fn samples_from(&self, from: usize) -> Vec<f32> {
        let buf = self.samples.lock();
        buf.get(from..).map(|s| s.to_vec()).unwrap_or_default()
    }
}

/// Where the mic's samples go (mono, at the mic's rate; none when only the
/// level is wanted) and its level for the meter.
#[derive(Clone)]
struct Meter {
    samples: Arc<Mutex<Vec<f32>>>,
    store: bool,
    level: Arc<AtomicU32>,
    peak: Arc<AtomicU32>,
}

impl Meter {
    /// Adds mono samples and updates the level.
    fn push(&self, mono: impl Iterator<Item = f32>) {
        let mut sum = 0f32;
        let mut n = 0usize;
        let mut buf = self.store.then(|| self.samples.lock());
        for v in mono {
            sum += v * v;
            n += 1;
            if let Some(buf) = buf.as_mut() {
                buf.push(v);
            }
        }
        drop(buf);
        if n > 0 {
            let rms = (sum / n as f32).sqrt();
            // Map speech-ish RMS (≈0.01..0.2) onto 0..1 for the meter.
            let shown = ((rms * 7.0).sqrt()).min(1.0);
            self.level.store(shown.to_bits(), Ordering::Relaxed);
            if rms > f32::from_bits(self.peak.load(Ordering::Relaxed)) {
                self.peak.store(rms.to_bits(), Ordering::Relaxed);
            }
        }
    }
}

/// Starts the mic on its own thread, which runs until `stop_rx` hears from
/// the recording and then says so on `done_tx`. Returns the mic's rate.
fn open_mic(mic: &str, meter: Meter, stop_rx: mpsc::Receiver<()>, done_tx: mpsc::Sender<()>) -> Result<u32, String> {
    // Linux: through the sound server (PipeWire or PulseAudio), which picks
    // the mic in its own settings. ALSA's "default" can be the bare sound
    // card, which the sound server holds, so ALSA said it was busy.
    #[cfg(target_os = "linux")]
    let (stop_rx, done_tx) = match pulse::start(meter.clone(), stop_rx, done_tx) {
        Ok(rate) => return Ok(rate),
        Err(pulse::Failed::NoServer(back)) => {
            crate::diag::log(&format!("mic: no sound server ({}), trying ALSA", back.why));
            (back.stop_rx, back.done_tx)
        }
        Err(pulse::Failed::Other(e)) => return Err(e),
    };
    open_cpal(mic, meter, stop_rx, done_tx)
}

fn open_cpal(mic: &str, meter: Meter, stop_rx: mpsc::Receiver<()>, done_tx: mpsc::Sender<()>) -> Result<u32, String> {
    let mic = mic.to_string();
    let (ready_tx, ready_rx) = mpsc::channel::<Result<u32, String>>();
    std::thread::Builder::new()
        .name("commabird-mic".into())
        .spawn(move || {
            let device = match pick_device(&mic) {
                Some(d) => d,
                None => {
                    let _ = ready_tx.send(Err("No microphone found. Plug one in or pick one in Settings.".into()));
                    return;
                }
            };
            let cfg = match device.default_input_config() {
                Ok(c) => c,
                Err(e) => {
                    let _ = ready_tx.send(Err(format!("Couldn't open the microphone ({e}).")));
                    return;
                }
            };
            let rate = cfg.sample_rate().0;
            let channels = cfg.channels() as usize;
            let stream_cfg: cpal::StreamConfig = cfg.clone().into();
            let res = match cfg.sample_format() {
                cpal::SampleFormat::F32 => build::<f32>(&device, &stream_cfg, channels, meter),
                cpal::SampleFormat::I16 => build::<i16>(&device, &stream_cfg, channels, meter),
                cpal::SampleFormat::U16 => build::<u16>(&device, &stream_cfg, channels, meter),
                cpal::SampleFormat::I32 => build::<i32>(&device, &stream_cfg, channels, meter),
                cpal::SampleFormat::U8 => build::<u8>(&device, &stream_cfg, channels, meter),
                other => Err(format!("Unsupported microphone format {other:?}.")),
            };
            let stream = match res.and_then(|s| s.play().map(|_| s).map_err(|e| e.to_string())) {
                Ok(s) => s,
                Err(e) => {
                    let msg = if e.to_lowercase().contains("denied") || e.contains("0x80070005") {
                        "Windows blocked the microphone. Allow it in Settings > Privacy > Microphone.".to_string()
                    } else {
                        format!("Couldn't start the microphone ({e}).")
                    };
                    let _ = ready_tx.send(Err(msg));
                    return;
                }
            };
            let _ = ready_tx.send(Ok(rate));
            let _ = stop_rx.recv();
            drop(stream);
            let _ = done_tx.send(());
        })
        .map_err(|e| e.to_string())?;
    ready_rx.recv_timeout(std::time::Duration::from_secs(5)).map_err(|_| "The microphone didn't respond.".to_string())?
}

/// Linux: the default mic through PulseAudio's API, which PipeWire answers
/// too (pipewire-pulse), the same way the computer's sound is heard.
#[cfg(target_os = "linux")]
mod pulse {
    use super::Meter;
    use libpulse_binding::def::BufferAttr;
    use libpulse_binding::sample::{Format, Spec};
    use libpulse_binding::stream::Direction;
    use libpulse_simple_binding::Simple;
    use std::sync::mpsc;

    /// The sound server makes the mic's sound this rate, in mono.
    const RATE: u32 = 48_000;
    /// 20 ms reads, so a stop is noticed quickly.
    const BLOCK: usize = RATE as usize / 50;

    /// No sound server: the channels come back for the ALSA way.
    pub struct NoServer {
        pub why: String,
        pub stop_rx: mpsc::Receiver<()>,
        pub done_tx: mpsc::Sender<()>,
    }

    pub enum Failed {
        NoServer(NoServer),
        Other(String),
    }

    pub fn start(meter: Meter, stop_rx: mpsc::Receiver<()>, done_tx: mpsc::Sender<()>) -> Result<u32, Failed> {
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), NoServer>>();
        let spawned = std::thread::Builder::new().name("commabird-mic".into()).spawn(move || {
            let spec = Spec { format: Format::F32le, channels: 1, rate: RATE };
            let attr = BufferAttr { maxlength: u32::MAX, tlength: u32::MAX, prebuf: u32::MAX, minreq: u32::MAX, fragsize: (BLOCK * 4) as u32 };
            let s = match Simple::new(None, "CommaBird", Direction::Record, None, "Dictation", &spec, None, Some(&attr)) {
                Ok(s) => s,
                Err(e) => {
                    let why = e.to_string().unwrap_or_else(|| "not running".into());
                    let _ = ready_tx.send(Err(NoServer { why, stop_rx, done_tx }));
                    return;
                }
            };
            let _ = ready_tx.send(Ok(()));
            let mut bytes = vec![0u8; BLOCK * 4];
            while let Err(mpsc::TryRecvError::Empty) = stop_rx.try_recv() {
                if let Err(e) = s.read(&mut bytes) {
                    crate::diag::log(&format!("mic: the sound server stopped sending ({})", e.to_string().unwrap_or_default()));
                    let _ = stop_rx.recv();
                    break;
                }
                meter.push(bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])));
            }
            drop(s);
            let _ = done_tx.send(());
        });
        spawned.map_err(|e| Failed::Other(e.to_string()))?;
        match ready_rx.recv_timeout(std::time::Duration::from_secs(5)) {
            Ok(Ok(())) => Ok(RATE),
            Ok(Err(back)) => Err(Failed::NoServer(back)),
            Err(_) => Err(Failed::Other("The microphone didn't respond.".into())),
        }
    }
}

/// How often the cleaner moves the mic on (live typing reads it every 300 ms).
const CLEAN_EVERY: std::time::Duration = std::time::Duration::from_millis(30);

/// Moves the mic's audio from `raw` to `out`, cleaned (echo::MicCleaner).
/// The computer's sound is started off to the side, since it can take a
/// moment: until it's heard the mic goes through as it is.
fn spawn_cleaner(raw: Arc<Mutex<Vec<f32>>>, out: Arc<Mutex<Vec<f32>>>, mic_rate: u32, hear_computer: bool) -> Result<Cleaner, String> {
    use crate::sysaudio::SystemAudio;
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (done_tx, done) = mpsc::channel::<()>();
    let (wake, woken) = mpsc::channel::<()>();
    let (sys_tx, sys_rx) = mpsc::channel::<SystemAudio>();
    if hear_computer {
        std::thread::Builder::new()
            .name("commabird-mic-sys".into())
            .spawn(move || match SystemAudio::start() {
                // Dictation already over: dropping it here stops it.
                Ok(sys) => drop(sys_tx.send(sys)),
                Err(e) => crate::diag::log(&format!("dictation: computer's sound not heard ({e}), mic as it is")),
            })
            .map_err(|e| e.to_string())?;
    }
    let flag = stop.clone();
    std::thread::Builder::new()
        .name("commabird-mic-clean".into())
        .spawn(move || {
            let mut mc = crate::echo::MicCleaner::new(mic_rate);
            let mut sys: Option<SystemAudio> = None;
            // Two buffers trade places with the mic's: it always gets one
            // with room in it, so its callback never allocates.
            let mut mic: Vec<f32> = Vec::with_capacity(mic_rate as usize);
            let take = |into: &mut Vec<f32>| {
                into.clear();
                std::mem::swap(&mut *raw.lock(), into);
            };
            loop {
                let last = flag.load(Ordering::SeqCst);
                if sys.is_none() {
                    if let Ok(s) = sys_rx.try_recv() {
                        // Its sound so far started now, as does the mic's
                        // still to be taken: they line up from here.
                        drop(s.take());
                        take(&mut mic);
                        let clean = mc.push(&mic, &[]);
                        out.lock().extend_from_slice(&clean);
                        mc.hear_computer();
                        sys = Some(s);
                    }
                }
                take(&mut mic);
                let computer = sys.as_ref().map(|s| s.take()).unwrap_or_default();
                let mut clean = mc.push(&mic, &computer);
                if last {
                    clean.extend(mc.finish());
                }
                out.lock().extend_from_slice(&clean);
                if last {
                    break;
                }
                // Woken at once when the recording stops, so its last words
                // aren't kept waiting for the next look.
                if let Err(mpsc::RecvTimeoutError::Disconnected) = woken.recv_timeout(CLEAN_EVERY) {
                    flag.store(true, Ordering::SeqCst);
                }
            }
            if let Some(share) = mc.paired_share() {
                crate::diag::log(&format!("dictation: computer's sound taken out of the mic, playing for {:.0}% of it", share * 100.0));
            }
            let _ = done_tx.send(());
            // Stopping the computer's sound can take a moment; nothing waits on it.
            drop(sys);
        })
        .map_err(|e| e.to_string())?;
    Ok(Cleaner { stop, wake, done })
}

fn build<T>(device: &cpal::Device, cfg: &cpal::StreamConfig, channels: usize, meter: Meter) -> Result<cpal::Stream, String>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = channels.max(1);
    device
        .build_input_stream(
            cfg,
            move |data: &[T], _| meter.push(data.chunks(channels).map(|frame| frame.iter().map(|s| f32::from_sample(*s)).sum::<f32>() / frame.len() as f32)),
            |e| log::warn!("mic stream error: {e}"),
            None,
        )
        .map_err(|e| e.to_string())
}
