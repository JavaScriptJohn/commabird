//! The offline speech engine (transcribe.cpp: Whisper, Parakeet and the
//! Silero voice detector) runs in a child process: CommaBird's own executable
//! started with [`WORKER_FLAG`]. A GPU driver fault, a ggml assert or a hang
//! then only takes the worker down. The app notices, starts a fresh worker
//! (CPU only, if the GPU was the likely cause) and tries once more, so the
//! user at worst waits a moment longer.
//!
//! Two workers at most: one holds a speech model, the other the voice
//! detector, so a dictation's voice check never waits behind a call's or a
//! file's transcription (or a speech model loading). Each quits on its own
//! when the app closes its input, and the app stops it after a while
//! without work so its memory goes back.
//!
//! Wire format, both ways: a frame is a little-endian u32 length plus JSON,
//! then a u32 length plus raw bytes (16 kHz mono f32 samples, or nothing).

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::io::{BufReader, BufWriter, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

/// First argument that turns the executable into an engine worker.
pub const WORKER_FLAG: &str = "--commabird-engine";
/// Second argument: use the CPU only (no Metal), after a GPU failure.
const CPU_FLAG: &str = "--cpu-only";
/// Stop the worker after this long without work, to free its memory.
const IDLE: Duration = Duration::from_secs(10 * 60);

#[derive(Serialize, Deserialize, Debug)]
#[serde(tag = "op", rename_all = "camelCase")]
enum Request {
    /// Load a speech model (if it isn't loaded) so the next run is quick.
    Load { path: String },
    /// Transcribe the samples that follow the frame.
    Transcribe {
        path: String,
        language: Option<String>,
        words: Vec<String>,
    },
    /// Find the speech in the samples that follow the frame.
    Vad { path: String },
}

#[derive(Serialize, Deserialize, Debug, Default)]
#[serde(rename_all = "camelCase")]
struct Reply {
    error: Option<String>,
    text: Option<String>,
    /// Speech found by the voice detector, as [start, end) sample offsets.
    segments: Option<Vec<(i64, i64)>>,
    /// Which compute device served the run ("CPU", "Metal", ...).
    backend: Option<String>,
}

fn write_frame(w: &mut impl Write, json: &[u8], bin: &[u8]) -> std::io::Result<()> {
    w.write_all(&(json.len() as u32).to_le_bytes())?;
    w.write_all(json)?;
    w.write_all(&(bin.len() as u32).to_le_bytes())?;
    w.write_all(bin)?;
    w.flush()
}

fn read_frame(r: &mut impl Read) -> std::io::Result<(Vec<u8>, Vec<u8>)> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len)?;
    let mut json = vec![0u8; u32::from_le_bytes(len) as usize];
    r.read_exact(&mut json)?;
    r.read_exact(&mut len)?;
    let mut bin = vec![0u8; u32::from_le_bytes(len) as usize];
    r.read_exact(&mut bin)?;
    Ok((json, bin))
}

fn to_bytes(pcm: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(pcm.len() * 4);
    for s in pcm {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

fn from_bytes(b: &[u8]) -> Vec<f32> {
    b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
}

// ---------------------------------------------------------------------------
// Worker side (the child process)
// ---------------------------------------------------------------------------

/// Whether this process was started as an engine worker.
pub fn is_worker() -> bool {
    std::env::args().nth(1).as_deref() == Some(WORKER_FLAG)
}

/// The worker's main loop: answers requests on stdin until the app closes it.
pub fn worker_main() -> ! {
    let cpu_only = std::env::args().any(|a| a == CPU_FLAG);
    transcribe_cpp::disable_logging();
    let mut input = BufReader::new(std::io::stdin().lock());
    let mut output = BufWriter::new(std::io::stdout().lock());
    let mut w = worker::Worker::new(cpu_only);
    while let Ok((json, bin)) = read_frame(&mut input) {
        let reply = match serde_json::from_slice::<Request>(&json) {
            Ok(req) => w.handle(req, &bin),
            Err(e) => Reply { error: Some(format!("bad request: {e}")), ..Default::default() },
        };
        let out = serde_json::to_vec(&reply).unwrap_or_default();
        if write_frame(&mut output, &out, &[]).is_err() {
            break;
        }
    }
    let _ = output.flush();
    quit(0)
}

/// Ends the process without C++ static destructors: on a Mac, ggml's Metal
/// code aborts in one of them, which would show a crash report.
fn quit(code: i32) -> ! {
    #[cfg(unix)]
    {
        extern "C" {
            fn _exit(code: i32) -> !;
        }
        unsafe { _exit(code) }
    }
    #[cfg(not(unix))]
    std::process::exit(code)
}

mod worker {
    use super::{from_bytes, Reply, Request};
    use transcribe_cpp::{Backend, Feature, Model, ModelOptions, RunExtension, RunOptions, Session, SessionOptions, VadOptions, VadSession, WhisperRunOptions};

    pub struct Worker {
        cpu_only: bool,
        asr: Option<(String, Model, Session)>,
        vad: Option<(String, VadSession)>,
    }

    fn threads() -> i32 {
        let n = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        n.clamp(1, 8) as i32
    }

    impl Worker {
        pub fn new(cpu_only: bool) -> Self {
            Worker { cpu_only, asr: None, vad: None }
        }

        fn options(&self) -> ModelOptions {
            ModelOptions { backend: if self.cpu_only { Backend::Cpu } else { Backend::Auto }, ..Default::default() }
        }

        fn asr(&mut self, path: &str) -> Result<&mut (String, Model, Session), String> {
            if self.asr.as_ref().is_none_or(|(p, _, _)| p != path) {
                // Free the old model first: two big models may not fit.
                self.asr = None;
                let model = Model::load_with(path, &self.options()).map_err(|e| format!("Couldn't load the offline model: {e}"))?;
                let session = model
                    .session_with(&SessionOptions { n_threads: threads(), ..Default::default() })
                    .map_err(|e| format!("Couldn't start the offline model: {e}"))?;
                self.asr = Some((path.to_string(), model, session));
            }
            Ok(self.asr.as_mut().expect("loaded"))
        }

        fn vad(&mut self, path: &str) -> Result<&mut VadSession, String> {
            if self.vad.as_ref().is_none_or(|(p, _)| p != path) {
                // The detector is tiny and quickest on the CPU.
                let opts = ModelOptions { backend: Backend::Cpu, ..Default::default() };
                let model = Model::load_with(path, &opts).map_err(|e| format!("Couldn't load the voice detector: {e}"))?;
                let session = model.vad_session().map_err(|e| e.to_string())?;
                self.vad = Some((path.to_string(), session));
            }
            Ok(&mut self.vad.as_mut().expect("loaded").1)
        }

        pub fn handle(&mut self, req: Request, bin: &[u8]) -> Reply {
            let r = match req {
                Request::Load { path } => self.asr(&path).map(|(_, m, _)| Reply { backend: Some(m.backend()), ..Default::default() }),
                Request::Transcribe { path, language, words } => self.transcribe(&path, language, words, &from_bytes(bin)),
                Request::Vad { path } => self.detect(&path, &from_bytes(bin)),
            };
            r.unwrap_or_else(|e| Reply { error: Some(e), ..Default::default() })
        }

        fn transcribe(&mut self, path: &str, language: Option<String>, words: Vec<String>, pcm: &[f32]) -> Result<Reply, String> {
            let (_, model, session) = self.asr(path)?;
            let mut opts = RunOptions::default();
            // A language the model can't take is left to the model to detect.
            if let Some(lang) = language.filter(|l| !l.is_empty() && l != "auto") {
                let known = model.capabilities().map(|c| c.languages.is_empty() || c.languages.iter().any(|x| x == &lang)).unwrap_or(true);
                if known {
                    opts.language = Some(lang);
                }
            }
            let words: Vec<String> = words.into_iter().filter(|w| !w.trim().is_empty()).collect();
            if model.arch().contains("whisper") {
                // Whisper takes spelling hints as its opening prompt, and its
                // own no-speech check drops segments it made up on silence.
                opts.family = Some(RunExtension::Whisper(WhisperRunOptions {
                    initial_prompt: (!words.is_empty()).then(|| words.join(", ")),
                    condition_on_prev_tokens: Some(false),
                    no_speech_thold: Some(0.8),
                    ..Default::default()
                }));
            } else if !words.is_empty() && model.supports(Feature::Vocabulary) {
                opts.vocabulary = words;
            }
            // Whisper wants at least a second; pad short clips with silence.
            let mut audio = pcm.to_vec();
            if audio.len() < 16_000 {
                audio.resize(16_100, 0.0);
            }
            let t = session.run(&audio, &opts).map_err(|e| format!("Offline transcription failed: {e}"))?;
            Ok(Reply { text: Some(t.text.trim().to_string()), backend: Some(model.backend()), ..Default::default() })
        }

        fn detect(&mut self, path: &str, pcm: &[f32]) -> Result<Reply, String> {
            let vad = self.vad(path)?;
            let opts = VadOptions { min_speech_ms: 120, ..Default::default() };
            let r = vad.run(pcm, &opts).map_err(|e| format!("Voice detection failed: {e}"))?;
            Ok(Reply { segments: Some(r.segments.iter().map(|s| (s.start_sample, s.end_sample)).collect()), ..Default::default() })
        }
    }
}

// ---------------------------------------------------------------------------
// App side (the supervisor)
// ---------------------------------------------------------------------------

struct Running {
    child: Child,
    input: BufWriter<ChildStdin>,
    replies: Receiver<std::io::Result<Reply>>,
    cpu_only: bool,
    /// The speech model the worker holds, if any.
    asr: Option<String>,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}


struct State {
    running: Option<Running>,
    last_used: Option<Instant>,
}

/// One worker process; a request holds its lock until the answer is back.
struct Slot {
    state: Mutex<State>,
    /// The voice detector's worker: on the CPU always (the detector is tiny
    /// and quickest there), so it is never a reason to give up the GPU.
    detector: bool,
}

/// Speech models (dictation, calls, files).
static SPEECH: Slot = Slot { state: Mutex::new(State { running: None, last_used: None }), detector: false };
/// The voice detector, which every dictation asks at its end.
static VOICE: Slot = Slot { state: Mutex::new(State { running: None, last_used: None }), detector: true };
/// Set once a speech worker died or hung on a GPU-capable build: later
/// workers use the CPU only, for the rest of this session.
static CPU_ONLY: AtomicBool = AtomicBool::new(false);
static IDLE_WATCH: std::sync::Once = std::sync::Once::new();

fn spawn(cpu_only: bool) -> Result<Running, String> {
    let exe = std::env::current_exe().map_err(|e| format!("Couldn't start the offline engine: {e}"))?;
    let mut cmd = Command::new(exe);
    cmd.arg(WORKER_FLAG);
    if cpu_only {
        cmd.arg(CPU_FLAG);
    }
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().map_err(|e| format!("Couldn't start the offline engine: {e}"))?;
    let input = BufWriter::new(child.stdin.take().ok_or("no engine input")?);
    let stdout = child.stdout.take().ok_or("no engine output")?;
    let (tx, replies) = mpsc::channel();
    std::thread::spawn(move || {
        let mut r = BufReader::new(stdout);
        loop {
            let reply = read_frame(&mut r).and_then(|(json, _)| serde_json::from_slice::<Reply>(&json).map_err(std::io::Error::other));
            let end = reply.is_err();
            if tx.send(reply).is_err() || end {
                break;
            }
        }
    });
    Ok(Running { child, input, replies, cpu_only, asr: None })
}

/// Stops each worker once it has sat idle for [`IDLE`].
fn watch_idle() {
    IDLE_WATCH.call_once(|| {
        std::thread::spawn(|| loop {
            std::thread::sleep(Duration::from_secs(60));
            for slot in [&SPEECH, &VOICE] {
                // Busy means a request is running: certainly not idle.
                if let Some(mut st) = slot.state.try_lock() {
                    if st.running.is_some() && st.last_used.is_some_and(|t| t.elapsed() > IDLE) {
                        st.running = None;
                    }
                }
            }
        });
    });
}

/// Sends one request. If the worker crashes or hangs, starts a fresh one and
/// tries once more (on the CPU only, where a GPU could be to blame).
fn call(slot: &Slot, req: &Request, pcm: &[f32], timeout: Duration) -> Result<Reply, String> {
    let json = serde_json::to_vec(req).map_err(|e| e.to_string())?;
    let bin = to_bytes(pcm);
    watch_idle();
    let mut guard = slot.state.lock();
    let st = &mut *guard;
    for attempt in 1..=2 {
        let cpu = slot.detector || CPU_ONLY.load(Ordering::Relaxed);
        if st.running.as_ref().is_some_and(|r| r.cpu_only != cpu) {
            st.running = None;
        }
        if st.running.is_none() {
            st.running = Some(spawn(cpu)?);
        }
        let run = st.running.as_mut().expect("running");
        let got = match write_frame(&mut run.input, &json, &bin) {
            Err(e) => Err(format!("it stopped ({e})")),
            Ok(()) => match run.replies.recv_timeout(timeout) {
                Ok(Ok(r)) => Ok(r),
                Ok(Err(e)) => Err(format!("it stopped ({e})")),
                Err(RecvTimeoutError::Timeout) => Err(format!("no answer in {} s", timeout.as_secs())),
                Err(RecvTimeoutError::Disconnected) => Err("it stopped".to_string()),
            },
        };
        st.last_used = Some(Instant::now());
        match got {
            Ok(reply) => {
                if let Request::Load { path } | Request::Transcribe { path, .. } = req {
                    if reply.error.is_none() {
                        run.asr = Some(path.clone());
                    }
                }
                return match reply.error.clone() {
                    Some(e) => Err(e),
                    None => Ok(reply),
                };
            }
            Err(e) => {
                let which = if slot.detector { "voice detector" } else { "offline engine" };
                crate::diag::log(&format!("{which}: {e} (try {attempt}, cpu only {cpu})"));
                st.running = None;
                if cfg!(target_os = "macos") && !slot.detector {
                    CPU_ONLY.store(true, Ordering::Relaxed);
                }
            }
        }
    }
    Err("The offline model stopped unexpectedly. Try again.".into())
}

/// Loads a speech model so the next dictation is quick. Returns the compute
/// device it runs on.
pub fn load(path: &str) -> Result<String, String> {
    let r = call(&SPEECH, &Request::Load { path: path.into() }, &[], Duration::from_secs(120))?;
    Ok(r.backend.unwrap_or_default())
}

/// Whether the worker already holds this model.
pub fn holds(path: &str) -> bool {
    SPEECH.state.try_lock().is_some_and(|st| st.running.as_ref().is_some_and(|r| r.asr.as_deref() == Some(path)))
}

/// Speech to text for 16 kHz mono samples.
pub fn transcribe(path: &str, pcm: &[f32], language: Option<String>, words: Vec<String>) -> Result<String, String> {
    let secs = pcm.len() as u64 / 16_000;
    let timeout = Duration::from_secs(60 + secs * 3);
    let r = call(&SPEECH, &Request::Transcribe { path: path.into(), language, words }, pcm, timeout)?;
    Ok(r.text.unwrap_or_default())
}

/// Where the voice detector hears speech in 16 kHz mono samples, as
/// [start, end) sample offsets.
pub fn speech(vad_path: &str, pcm: &[f32]) -> Result<Vec<(usize, usize)>, String> {
    let r = call(&VOICE, &Request::Vad { path: vad_path.into() }, pcm, Duration::from_secs(20))?;
    Ok(r.segments.unwrap_or_default().into_iter().map(|(a, b)| (a.max(0) as usize, b.max(0) as usize)).collect())
}

/// Stops the workers now (before quitting or deleting a model).
pub fn stop() {
    SPEECH.state.lock().running = None;
    VOICE.state.lock().running = None;
}

/// Ends a test switch's run: stops the workers, then the process.
pub fn done(code: i32) -> ! {
    stop();
    quit(code)
}

/// `CommaBird --commabird-engine-bench <model> <vad> <16 kHz WAV>...`: times the
/// engine through the same worker the app uses, for testing on a machine.
pub fn bench(args: &[String]) -> ! {
    let (model, vad, files) = match args {
        [m, v, files @ ..] if !files.is_empty() => (m, v, files),
        _ => {
            eprintln!("usage: --commabird-engine-bench <model> <vad model> <wav>...");
            std::process::exit(2)
        }
    };
    let t = Instant::now();
    match load(model) {
        Ok(b) => println!("load {:.2}s on {b}", t.elapsed().as_secs_f32()),
        Err(e) => {
            println!("load failed: {e}");
            std::process::exit(1)
        }
    }
    for f in files {
        let wav = std::fs::read(f).unwrap_or_default();
        let pcm = crate::dsp::wav_samples(&wav);
        let secs = pcm.len() as f32 / 16_000.0;
        let t = Instant::now();
        let segs = speech(vad, &pcm);
        let vad_s = t.elapsed().as_secs_f32();
        let t = Instant::now();
        let text = transcribe(model, &pcm, Some("en".into()), vec![]);
        let asr_s = t.elapsed().as_secs_f32();
        println!("{f}: {secs:.1}s audio, vad {vad_s:.3}s {:?}, asr {asr_s:.2}s ({:.0}x realtime)", segs, secs / asr_s.max(0.001));
        println!("  {text:?}");
    }
    stop();
    quit(0)
}
