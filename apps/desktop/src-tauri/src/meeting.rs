//! Recording a call or meeting: the mic (You) and, where the system allows,
//! the computer's sound (Them), each written to its own WAV as it records,
//! so a long call doesn't sit in memory and a crash keeps what was said.
//!
//! While it records, each side is cut into turns at its pauses (calllive.rs)
//! and every turn is transcribed as soon as it's done, so the transcript
//! fills in live and stopping leaves only the last few seconds to do. On
//! speakers the mic hears the other side too: an echo canceller takes their
//! voice out of the mic first (echo.rs), lines of theirs still left on it
//! are dropped, and the lines merge into one transcript (calllines.rs).

use crate::callaudio::{Resampler, WavWriter};
use crate::calllines::{self, Line, Side};
use crate::calllive::{Live, Piece};
use crate::callturn::{self, Floors};
use crate::echo::EchoCanceller;
use crate::files::{Store, Transcript};
use crate::sysaudio::{self, SystemAudio};
use crate::{audio, diag, dsp, local, pipeline, textflow};
use parking_lot::Mutex;
use serde::Serialize;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use tokio::sync::mpsc;

const RATE: u32 = dsp::TARGET_RATE;

pub struct Meeting {
    id: String,
    dir: PathBuf,
    started: Instant,
    stop: Arc<AtomicBool>,
    worker: std::thread::JoinHandle<Result<(), String>>,
    cutter: std::thread::JoinHandle<()>,
    writer: tauri::async_runtime::JoinHandle<Written>,
    /// The lines so far, as the screen shows them.
    shown: Arc<Mutex<LiveLines>>,
    /// Set once stopped: the transcriber then reports its progress.
    stopping: Arc<AtomicBool>,
    /// Turns waiting to be transcribed, for the progress at the end.
    waiting: Arc<AtomicUsize>,
    /// Names to spell right in this call (who was invited, from the
    /// calendar), joining the word list once they're known.
    pub words: Arc<Mutex<Vec<String>>>,
}

/// The transcript so far, while a call records.
#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveLines {
    pub lines: Vec<Line>,
    /// Why a part couldn't be transcribed yet (it's tried again at the end).
    pub problem: Option<String>,
}

/// The cutter's news for the transcriber: turns that are done, up to
/// where the other side has nothing more to come, and each side's
/// background level so far.
struct Batch {
    pieces: Vec<Piece>,
    them_clear: usize,
    floors: Floors,
}

/// What the transcriber made of the call.
struct Written {
    lines: Vec<Line>,
    failed: usize,
    error: Option<String>,
}

/// What the screen shows once recording has started.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Started {
    /// Whether the computer's sound (the other side of a call) is recorded.
    pub them: bool,
    /// Why only the mic is recorded, when it is.
    pub note: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Tick {
    me: f32,
    them: Option<f32>,
    secs: u64,
}

/// Where a call's audio lives: one folder per call under `root`.
pub fn audio_dir(root: &Path, id: &str) -> PathBuf {
    root.join(id)
}

pub fn start(app: AppHandle, mic: &str, root: &Path, cfg: crate::config::NativeConfig) -> Result<(Meeting, Started), String> {
    let id = uuid::Uuid::new_v4().to_string();
    let dir = audio_dir(root, &id);
    std::fs::create_dir_all(&dir).map_err(|e| format!("Couldn't make a folder for the recording ({e})."))?;
    let rec = audio::Recording::start(mic)?;
    let (sys, note) = if sysaudio::supported() {
        match SystemAudio::start() {
            Ok(s) => (Some(s), None),
            Err(e) => {
                diag::log(&format!("call recording: mic only, the computer's sound: {e}"));
                (None, Some(e))
            }
        }
    } else {
        let why = if cfg!(target_os = "macos") {
            "Hearing the Mac's own sound needs macOS 14.2 or later, so this records your mic only."
        } else {
            "This computer records your mic only for now."
        };
        (None, Some(why.to_string()))
    };
    diag::log(&format!("call recording: started, mic {} Hz, computer's sound {}", rec.rate(), if sys.is_some() { "on" } else { "off" }));
    let mut me_w = WavWriter::create(&dir.join("me.wav"), RATE).map_err(|e| format!("Couldn't save the recording ({e})."))?;
    let mut them_w = match &sys {
        Some(_) => Some(WavWriter::create(&dir.join("them.wav"), RATE).map_err(|e| format!("Couldn't save the recording ({e})."))?),
        None => None,
    };
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let started = Instant::now();
    let them = sys.is_some();
    // Recorded audio goes to the cutter, the cutter's turns to the transcriber.
    let (audio_tx, audio_rx) = std::sync::mpsc::channel::<(Vec<f32>, Vec<f32>)>();
    let (turn_tx, turn_rx) = mpsc::unbounded_channel::<Batch>();
    let tick_app = app.clone();
    let worker = std::thread::Builder::new()
        .name("commabird-meeting".into())
        .spawn(move || -> Result<(), String> {
            let app = tick_app;
            let mut me_rs = Resampler::new(rec.rate(), RATE);
            // The room's steady noise turned down, and on speakers the
            // other side's voice taken out, before anything else hears the
            // mic (the meter included, so it rests when nobody talks).
            let mut ec = EchoCanceller::for_call(sys.is_some());
            let mut level = 0.0f32;
            let mut failed: Option<String> = None;
            let mut tick = 0u32;
            while !flag.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(250));
                tick += 1;
                let me = me_rs.push(&rec.take_samples());
                let th = match (&sys, them_w.as_mut()) {
                    (Some(sys), Some(w)) => {
                        let th = sys.take();
                        write(w, &th, &mut failed);
                        th
                    }
                    _ => Vec::new(),
                };
                let me = ec.process(&me, &th);
                if !me.is_empty() {
                    let now = dsp::rms(&me);
                    level = if tick % 2 == 1 { now } else { level.max(now) };
                }
                write(&mut me_w, &me, &mut failed);
                let _ = audio_tx.send((me, th));
                if tick % 2 == 0 {
                    let _ = app.emit("meeting:tick", Tick { me: level, them: sys.as_ref().map(|s| s.level()), secs: started.elapsed().as_secs() });
                }
            }
            let me = me_rs.push(&rec.take_samples());
            drop(rec.finish());
            let mut th = Vec::new();
            if let (Some(sys), Some(mut w)) = (sys, them_w) {
                th = sys.finish();
                write(&mut w, &th, &mut failed);
                let _ = w.finish();
            }
            let mut me = ec.process(&me, &th);
            me.extend(ec.finish());
            if them {
                diag::log(&format!(
                    "call recording: echo canceller had the computer's sound for {:.0}% of the call",
                    ec.paired_share() * 100.0
                ));
            }
            write(&mut me_w, &me, &mut failed);
            let _ = audio_tx.send((me, th));
            let _ = me_w.finish();
            match failed {
                Some(e) => Err(e),
                None => Ok(()),
            }
        })
        .map_err(|e| e.to_string())?;
    let cutter = std::thread::Builder::new()
        .name("commabird-meeting-cut".into())
        .spawn(move || cut(audio_rx, turn_tx, them))
        .map_err(|e| e.to_string())?;
    let shown = Arc::new(Mutex::new(LiveLines::default()));
    let stopping = Arc::new(AtomicBool::new(false));
    let waiting = Arc::new(AtomicUsize::new(0));
    let words = Arc::new(Mutex::new(Vec::new()));
    let writer = tauri::async_runtime::spawn(transcribe_turns(app, cfg, turn_rx, shown.clone(), stopping.clone(), waiting.clone(), words.clone()));
    let info = Started { them, note };
    Ok((Meeting { id, dir, started, stop, worker, cutter, writer, shown, stopping, waiting, words }, info))
}

/// The lines so far of the call being recorded.
pub fn live(m: &Meeting) -> LiveLines {
    m.shown.lock().clone()
}

/// Cuts the recorded audio into turns, looking every second, until the
/// recording ends; then every turn left is done.
fn cut(audio: std::sync::mpsc::Receiver<(Vec<f32>, Vec<f32>)>, turns: mpsc::UnboundedSender<Batch>, them: bool) {
    let mut live = Live::new(them);
    let mut detect = |_: Side, pcm: &[f32]| talking(pcm);
    let mut looked = 0;
    // Each side's newest audio, until there's enough to learn its background from.
    let mut floors = Floors::default();
    let (mut me_new, mut them_new) = (Vec::new(), Vec::new());
    while let Ok((me, th)) = audio.recv() {
        live.push(&me, &th);
        me_new.extend_from_slice(&me);
        them_new.extend_from_slice(&th);
        for (side, new) in [(Side::Me, &mut me_new), (Side::Them, &mut them_new)] {
            if new.len() >= 5 * RATE as usize {
                floors.learn(side, new);
                new.clear();
            }
        }
        if live.recorded() >= looked + RATE as usize {
            looked = live.recorded();
            let pieces = live.step(&mut detect, false);
            let _ = turns.send(Batch { pieces, them_clear: live.them_clear(), floors });
        }
    }
    let pieces = live.step(&mut detect, true);
    let _ = turns.send(Batch { pieces, them_clear: usize::MAX, floors });
}

/// Transcribes each turn as the cutter hands it over and shows the lines so
/// far. A line of yours waits until the other side's turns around it are in,
/// so a copy of their voice on your mic never shows before it's dropped.
async fn transcribe_turns(
    app: AppHandle,
    mut cfg: crate::config::NativeConfig,
    mut rx: mpsc::UnboundedReceiver<Batch>,
    shown: Arc<Mutex<LiveLines>>,
    stopping: Arc<AtomicBool>,
    waiting: Arc<AtomicUsize>,
    words: Arc<Mutex<Vec<String>>>,
) -> Written {
    let mut words_added = 0;
    let mut queue: VecDeque<Piece> = VecDeque::new();
    let mut clear = 0usize;
    let mut floors = Floors::default();
    let mut open = true;
    let mut lines: Vec<Line> = Vec::new();
    let mut failed: Vec<Piece> = Vec::new();
    let mut error: Option<String> = None;
    let mut finished = 0usize;
    loop {
        loop {
            match rx.try_recv() {
                Ok(b) => {
                    queue.extend(b.pieces);
                    clear = b.them_clear;
                    floors = b.floors;
                }
                Err(mpsc::error::TryRecvError::Empty) => break,
                Err(mpsc::error::TryRecvError::Disconnected) => {
                    open = false;
                    break;
                }
            }
        }
        waiting.store(queue.len(), Ordering::Relaxed);
        let Some(p) = queue.pop_front() else {
            if !open {
                break;
            }
            match rx.recv().await {
                Some(b) => {
                    queue.extend(b.pieces);
                    clear = b.them_clear;
                    floors = b.floors;
                    show(&app, &shown, &lines, clear, &queue, None);
                }
                None => open = false,
            }
            continue;
        };
        let report = |stage: &'static str| {
            if stopping.load(Ordering::Relaxed) {
                progress(&app, stage, finished, finished + queue.len() + 1);
            }
        };
        report("transcribing");
        {
            let w = words.lock();
            for name in w.iter().skip(words_added) {
                if !cfg.dictionary.iter().any(|d| d.eq_ignore_ascii_case(name)) {
                    cfg.dictionary.push(name.clone());
                }
            }
            words_added = w.len();
        }
        let floor = floors.get(p.turn.side);
        match transcribe_piece(&p, &cfg, floor, &said_so_far(&lines), &report).await {
            Ok(Some(line)) => lines.push(line),
            Ok(None) => {}
            Err(e) => {
                diag::log(&format!("call recording: a turn at {} wasn't transcribed: {e}", calllines::clock(calllines::ms(p.turn.a))));
                error = Some(e);
                failed.push(p);
            }
        }
        if stopping.load(Ordering::Relaxed) {
            finished += 1;
        }
        let problem = (!failed.is_empty()).then(|| error.clone()).flatten();
        show(&app, &shown, &lines, clear, &queue, problem);
    }
    // One more try for the turns that failed (the connection may be back).
    let retry = std::mem::take(&mut failed);
    let total = retry.len();
    for (i, p) in retry.into_iter().enumerate() {
        progress(&app, "transcribing", i, total);
        let floor = floors.get(p.turn.side);
        match transcribe_piece(&p, &cfg, floor, &said_so_far(&lines), &|_| {}).await {
            Ok(Some(line)) => lines.push(line),
            Ok(None) => {}
            Err(e) => {
                error = Some(e);
                failed.push(p);
            }
        }
    }
    waiting.store(0, Ordering::Relaxed);
    Written { lines, failed: failed.len(), error }
}

/// The last words of the call so far, for telling a made-up line in another
/// alphabet from the language the call is in.
fn said_so_far(lines: &[Line]) -> String {
    let mut out = String::new();
    for l in lines.iter().rev().take(12) {
        out.insert_str(0, &format!("{} ", l.text));
    }
    out
}

/// One turn's line, or `None` for a turn too short to hold a word or with
/// nothing kept of what the model wrote (see callturn.rs). The word list
/// goes with a turn only when a voice can be heard in it (`floor`: its
/// side's background level). Waits and tries again when the provider asks
/// to slow down.
async fn transcribe_piece(
    p: &Piece,
    cfg: &crate::config::NativeConfig,
    floor: f32,
    said: &str,
    report: &(dyn Fn(&'static str) + Sync),
) -> Result<Option<Line>, String> {
    if p.pcm.len() < RATE as usize / 5 {
        return Ok(None);
    }
    let plan = callturn::plan(&p.pcm, floor);
    let plain;
    let cfg = if plan.hints || cfg.dictionary.is_empty() {
        cfg
    } else {
        plain = pipeline::without_hints(cfg);
        &plain
    };
    let wav = dsp::wav_of(&p.pcm);
    let mut tries = 0;
    let text = loop {
        match pipeline::speech_only(wav.clone(), cfg).await {
            Ok(t) => break t,
            Err(e) if e.code == 429 && tries < 4 => {
                tries += 1;
                report("waiting");
                tokio::time::sleep(Duration::from_secs(20 * tries)).await;
            }
            Err(e) => return Err(e.message),
        }
    };
    let kept = callturn::keep(&text, &plan, &cfg.dictionary, &cfg.language, Some(said));
    if kept.trim() != text.trim() {
        diag::log(&format!(
            "call recording: kept {} of {} words of a {} ms turn ({} ms voiced, word list {})",
            textflow::word_count(&kept),
            textflow::word_count(&text),
            calllines::ms(p.turn.b - p.turn.a),
            plan.voiced_ms,
            if plan.hints { "sent" } else { "held back" }
        ));
    }
    if kept.trim().is_empty() {
        return Ok(None);
    }
    let t = p.turn;
    Ok(Some(Line { side: t.side, start_ms: calllines::ms(t.a), end_ms: calllines::ms(t.b), text: calllines::capitalized(&kept) }))
}

/// Updates the lines on screen: the other side's lines as they come, and
/// each of yours once nothing of theirs from the same time is still to come.
fn show(app: &AppHandle, shown: &Mutex<LiveLines>, lines: &[Line], clear: usize, queue: &VecDeque<Piece>, problem: Option<String>) {
    let pending = queue.iter().filter(|p| p.turn.side == Side::Them).map(|p| p.turn.a).min().unwrap_or(usize::MAX);
    let until = clear.min(pending);
    let until_ms = if until == usize::MAX { u64::MAX } else { calllines::ms(until) };
    let (kept, _) = calllines::drop_echo(calllines::in_order(lines.to_vec()));
    let visible: Vec<Line> = kept.into_iter().filter(|l| l.side == Side::Them || l.end_ms <= until_ms).collect();
    let mut s = shown.lock();
    if s.lines == visible && s.problem == problem {
        return;
    }
    *s = LiveLines { lines: visible, problem };
    let _ = app.emit("meeting:live", s.clone());
}

/// Appends to a track's file; the first failure (a full disk) is kept and
/// later writes skipped.
fn write(w: &mut WavWriter, s: &[f32], failed: &mut Option<String>) {
    if failed.is_none() {
        if let Err(e) = w.write(s) {
            *failed = Some(format!("Couldn't keep saving the recording ({e})."));
        }
    }
}

/// The voice detector's stretches of talking in a whole track, in blocks of
/// two minutes so a long call goes through the engine in steps. Loudness
/// stands in when the detector isn't there.
fn talking(pcm: &[f32]) -> Vec<(usize, usize)> {
    talking_by(pcm, &local::speech_in)
}

/// [`talking`] with the voice detector given.
pub(crate) fn talking_by(pcm: &[f32], vad: &dyn Fn(&[f32]) -> Option<Vec<(usize, usize)>>) -> Vec<(usize, usize)> {
    const BLOCK: usize = 120 * RATE as usize;
    let mut segments: Vec<(usize, usize)> = Vec::new();
    let mut at = 0;
    while at < pcm.len() {
        let end = (at + BLOCK).min(pcm.len());
        match vad(&pcm[at..end]) {
            Some(s) => segments.extend(s.into_iter().map(|(a, b)| (a + at, b + at))),
            None => return calllines::loud_spans(pcm),
        }
        at = end;
    }
    // 0.25 s around each word, joined across quiet under 0.6 s.
    dsp::speech_spans(&segments, pcm.len(), RATE as usize / 4, RATE as usize * 6 / 10)
}

fn progress(app: &AppHandle, stage: &'static str, done: usize, total: usize) {
    #[derive(Clone, Serialize)]
    struct P {
        job: &'static str,
        stage: &'static str,
        done: usize,
        total: usize,
    }
    let _ = app.emit("files:progress", P { job: "meeting", stage, done, total });
}

fn humantime(secs: u64) -> String {
    let m = secs / 60;
    if m >= 60 {
        format!("{}h {}m", m / 60, m % 60)
    } else if m > 0 {
        format!("{m} min")
    } else {
        format!("{secs} s")
    }
}

/// Stops recording and finishes the transcript: by now only the turns of
/// the last few seconds are left to transcribe.
pub async fn finish(app: AppHandle, store: Arc<Store>, meeting: Meeting) -> Result<Transcript, String> {
    meeting.stop.store(true, Ordering::Relaxed);
    meeting.stopping.store(true, Ordering::Relaxed);
    let elapsed = meeting.started.elapsed();
    let left = meeting.waiting.load(Ordering::Relaxed);
    progress(&app, "transcribing", 0, left + 1);
    let (worker, cutter) = (meeting.worker, meeting.cutter);
    let saved = tauri::async_runtime::spawn_blocking(move || {
        let saved = worker.join();
        let _ = cutter.join();
        saved
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|_| "The recording stopped unexpectedly.".to_string())?;
    if let Err(e) = saved {
        diag::log(&format!("call recording: {e}"));
    }
    let written = meeting.writer.await.map_err(|e| e.to_string())?;
    progress(&app, "done", 1, 1);
    let lines = calllines::in_order(written.lines);
    let (lines, echoed) = calllines::drop_echo(lines);
    if echoed > 0 {
        diag::log(&format!("call recording: dropped {echoed} of the mic's lines as the other side's voice from the speakers"));
    }
    let (lines, quiet) = drop_quiet(lines, &meeting.dir);
    if quiet > 0 {
        diag::log(&format!("call recording: dropped {quiet} short lines too quiet to be anyone talking"));
    }
    let theirs = lines.iter().filter(|l| l.side == Side::Them).count();
    diag::log(&format!(
        "call recording: {} s, {} lines ({} yours, {} theirs), {} turns not transcribed, {} s to finish after stop",
        elapsed.as_secs(),
        lines.len(),
        lines.len() - theirs,
        theirs,
        written.failed,
        meeting.started.elapsed().saturating_sub(elapsed).as_secs()
    ));
    if lines.is_empty() {
        if let Some(e) = written.error {
            // Keep the audio: nothing was transcribed, but the call was recorded.
            return Err(e);
        }
        let _ = std::fs::remove_dir_all(&meeting.dir);
        return Err("Didn't hear anything in that recording.".into());
    }
    if written.failed > 0 {
        let parts = if written.failed == 1 { "One part".to_string() } else { format!("{} parts", written.failed) };
        let why = written.error.unwrap_or_default();
        let _ = app.emit("meeting:note", format!("{parts} of the call couldn't be transcribed ({why}). The rest is in the transcript."));
    }
    let two = calllines::two_sided(&lines);
    let title = format!("{}, {}", if two { "Call" } else { "Meeting" }, humantime(elapsed.as_secs()));
    let t = Transcript {
        id: meeting.id,
        title,
        created_at: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0),
        duration_ms: elapsed.as_millis() as u64,
        source: "meeting".into(),
        text: calllines::text(&lines, ""),
        summary: None,
        lines,
        them_name: None,
        audio: Some(meeting.dir.to_string_lossy().into_owned()),
        event: None,
    };
    store.add(t.clone());
    Ok(t)
}

/// Takes out short lines too quiet to be anyone talking: a "Yeah." the
/// speech model made of room noise or a game's sound reaching the mic (see
/// callturn::too_quiet). Each side's speech level is taken over the whole
/// call, read back from the saved recording in `dir`.
pub(crate) fn drop_quiet(lines: Vec<Line>, dir: &Path) -> (Vec<Line>, usize) {
    let read = |l: &Line| {
        let path = dir.join(if l.side == Side::Me { "me.wav" } else { "them.wav" });
        let n = (l.end_ms.saturating_sub(l.start_ms) * 16) as usize;
        crate::callaudio::read_wav_range(&path, l.start_ms * 16, n).unwrap_or_default()
    };
    let level = |side: Side| {
        let frames = lines.iter().filter(|l| l.side == side && !callturn::is_short(&l.text)).flat_map(|l| callturn::frame_db(&read(l)));
        callturn::speech_level(frames.collect())
    };
    let (me, them) = (level(Side::Me), level(Side::Them));
    let before = lines.len();
    let kept: Vec<Line> = lines
        .into_iter()
        .filter(|l| {
            let level = if l.side == Side::Me { me } else { them };
            !(callturn::is_short(&l.text) && level.is_some_and(|v| callturn::too_quiet(&read(l), v)))
        })
        .collect();
    let dropped = before - kept.len();
    (kept, dropped)
}

/// `CommaBird --commabird-call-test <vad.gguf> <me.wav> <them.wav | -> [model]`:
/// plays two 16 kHz mono WAVs through the live cutter as if they were being
/// recorded, with the real voice detector, and prints each turn as it's
/// handed out (when, and how long the detector took), then the lines (with
/// an offline model given, each turn transcribed by it).
pub fn call_test(args: &[String]) -> ! {
    let (vad, me, them, model) = match args {
        [v, m, t, rest @ ..] => (v.clone(), m, t, rest.first().cloned()),
        _ => {
            eprintln!("usage: --commabird-call-test <vad.gguf> <me.wav> <them.wav | -> [offline model]");
            std::process::exit(2)
        }
    };
    let read = |p: &str| crate::callaudio::read_wav(Path::new(p)).unwrap_or_else(|e| {
        eprintln!("{p}: {e}");
        std::process::exit(2)
    });
    let me = read(me);
    let them = if them == "-" { Vec::new() } else { read(them) };
    let has_them = !them.is_empty();
    // As when recording: the other side's voice is taken out of the mic first.
    let me = if has_them {
        let mut ec = EchoCanceller::for_call(true);
        let mut clean = Vec::with_capacity(me.len());
        for (i, c) in me.chunks(RATE as usize / 4).enumerate() {
            let from = (i * RATE as usize / 4).min(them.len());
            let to = (from + c.len()).min(them.len());
            clean.extend(ec.process(c, &them[from..to]));
        }
        clean.extend(ec.finish());
        let rms = |v: &[f32]| (v.iter().map(|x| x * x).sum::<f32>() / v.len().max(1) as f32).sqrt();
        println!("echo canceller: mic level {:.4} before, {:.4} after", rms(&me), rms(&clean));
        clean
    } else {
        me
    };
    let detector = |pcm: &[f32]| match crate::engine::speech(&vad, pcm) {
        Ok(s) => Some(s),
        Err(e) => {
            eprintln!("voice detector: {e}");
            None
        }
    };
    let mut slowest = Duration::ZERO;
    let mut total = Duration::ZERO;
    let mut looks = 0u32;
    let mut detect = |_: Side, pcm: &[f32]| {
        let t = Instant::now();
        let s = talking_by(pcm, &detector);
        let d = t.elapsed();
        slowest = slowest.max(d);
        total += d;
        looks += 1;
        s
    };
    let mut live = Live::new(has_them);
    let q = RATE as usize / 4;
    let mut pieces: Vec<Piece> = Vec::new();
    let mut at = 0;
    let mut looked = 0;
    let secs = |n: usize| n as f32 / RATE as f32;
    let report = |p: Vec<Piece>, now: usize, out: &mut Vec<Piece>| {
        for p in p {
            println!("{:7.2}s  {:4}  {:7.2} - {:7.2}  (out {:.1} s after it ended)", secs(now), if p.turn.side == Side::Me { "you" } else { "them" }, secs(p.turn.a), secs(p.turn.b), secs(now.saturating_sub(p.turn.b)));
            out.push(p);
        }
    };
    while at < me.len().max(them.len()) {
        let end = at + q;
        let cut = |v: &[f32]| v[at.min(v.len())..end.min(v.len())].iter().copied().chain(std::iter::repeat(0.0)).take(q).collect::<Vec<f32>>();
        live.push(&cut(&me), &if has_them { cut(&them) } else { Vec::new() });
        at = end;
        if live.recorded() >= looked + RATE as usize {
            looked = live.recorded();
            let p = live.step(&mut detect, false);
            report(p, at, &mut pieces);
        }
    }
    let p = live.step(&mut detect, true);
    report(p, at, &mut pieces);
    println!("detector: {looks} looks, {:.1} ms on average, slowest {} ms", total.as_secs_f32() * 1000.0 / looks.max(1) as f32, slowest.as_millis());
    let mut lines = Vec::new();
    for p in &pieces {
        let text = match &model {
            Some(m) => crate::engine::transcribe(m, &p.pcm, Some("en".into()), Vec::new()).unwrap_or_else(|e| format!("[{e}]")),
            None => String::from("…"),
        };
        lines.push(Line { side: p.turn.side, start_ms: calllines::ms(p.turn.a), end_ms: calllines::ms(p.turn.b), text: text.trim().to_string() });
    }
    let (lines, dropped) = calllines::drop_echo(calllines::in_order(lines));
    println!("\n{} lines, {dropped} dropped as echo\n", lines.len());
    print!("{}", calllines::markdown("Call test", &lines, "", None));
    crate::engine::stop();
    std::process::exit(0)
}
