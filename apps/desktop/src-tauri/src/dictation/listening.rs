//! Hearing a dictation, whether sent as one recording or in pieces.

use super::{Shared, CHUNK_FORCE_S, CHUNK_MIN_S, LIVE_FORCE_S, LIVE_MIN_S};
use crate::{audio, diag, dsp, engine, hearing, local, pipeline};
use parking_lot::Mutex;
use std::path::PathBuf;

/// The start of the last few dictations, to tell which alphabet this person
/// dictates in (see textflow::drop_stray_script). None with no history yet.
pub(super) fn recent_writing(core: &Shared) -> Option<String> {
    let h = core.history.lock();
    let s = h
        .iter()
        .filter(|e| e.error.is_none() && !e.raw.trim().is_empty())
        .take(5)
        .map(|e| e.raw.chars().take(200).collect::<String>())
        .collect::<Vec<_>>()
        .join(" ");
    Some(s).filter(|s| !s.trim().is_empty())
}

/// The language this person's last dictations were in, when they agree
/// (see hearing::usual_language). A speech model's guess of another one is
/// checked before it is believed.
pub(super) fn usual_language(core: &Shared) -> Option<String> {
    let h = core.history.lock();
    hearing::usual_language(h.iter().filter(|e| e.error.is_none()).filter_map(|e| e.lang.as_deref()))
}

/// The room's background level heard in earlier recordings, with the
/// microphone it was heard on (prefs.mic; "" is the system default).
static ROOM: Mutex<(String, f32)> = Mutex::new((String::new(), 0.0));

/// The room's level remembered for this microphone, 0 when not known yet.
pub(super) fn remembered_floor(mic: &str) -> f32 {
    let r = ROOM.lock();
    if r.0 == mic { r.1 } else { 0.0 }
}

/// The background level to judge a whole recording against (see
/// dsp::room_floor), and the recording's own level, which teaches the room's
/// (see learn_room).
pub(super) fn floor_of(captured: &audio::Captured, mic: &str) -> (f32, f32) {
    let own = dsp::noise_floor(&captured.raw, captured.rate);
    (dsp::room_floor(own, remembered_floor(mic)), own)
}

/// Widening around each stretch of talking, and the quiet left between two.
const VAD_PAD: usize = 4_800; // 0.3 s
const VAD_JOIN: usize = 16_000; // 1 s
const VAD_GAP: usize = 8_000; // 0.5 s

/// What the voice detector made of 16 kHz audio: the stretches to keep
/// (each widened a little, near ones joined), and how long the talking
/// itself was in milliseconds. `None` when the detector isn't available.
fn vad_heard(pcm16: &[f32]) -> Option<(Vec<(usize, usize)>, u32)> {
    let segments = local::speech_in(pcm16)?;
    let talk_ms = dsp::spans_ms(&segments);
    Some((dsp::speech_spans(&segments, pcm16.len(), VAD_PAD, VAD_JOIN), talk_ms))
}

/// A stretch of audio as CommaBird's own ears heard it, before any speech model
/// does: what they made of it, what to do with it (see hearing.rs), and the
/// audio to send, cut down to its talking where the detector found some.
/// The quiet around the talking is where a speech model makes words up.
pub(super) struct Listened {
    pub(super) ears: hearing::Ears,
    pub(super) verdict: hearing::Verdict,
    pub(super) wav: Vec<u8>,
}

/// Listens to `raw` (at `rate`; `wav` is the same audio, ready to send)
/// against the room's level `floor`. Runs the voice detector: not for an
/// async task's own thread (see [`listen_apart`]).
pub(super) fn listen(raw: &[f32], rate: u32, floor: f32, wav: Vec<u8>) -> Listened {
    listen_with(dsp::voiced_ms(raw, rate, floor), dsp::heard_talking(raw, rate, floor), wav)
}

/// [`listen`], given the level and pitch checks' findings.
pub(super) fn listen_with(loud_ms: u32, pitch: bool, wav: Vec<u8>) -> Listened {
    let pcm16 = dsp::wav_samples(&wav);
    let found = vad_heard(&pcm16);
    let ears = hearing::Ears { loud_ms, pitch, detector_ms: found.as_ref().map(|f| f.1) };
    let verdict = hearing::judge_recording(ears, &pcm16);
    let wav = match &found {
        Some((spans, _)) if verdict.sent() => trimmed_wav(&pcm16, spans).unwrap_or(wav),
        _ => wav,
    };
    Listened { ears, verdict, wav }
}

/// [`listen`] from an async task: the voice detector runs on another thread.
pub(super) async fn listen_apart(raw: &[f32], rate: u32, floor: f32, wav: Vec<u8>) -> Listened {
    let (loud_ms, pitch) = (dsp::voiced_ms(raw, rate, floor), dsp::heard_talking(raw, rate, floor));
    let spare = wav.clone();
    tauri::async_runtime::spawn_blocking(move || listen_with(loud_ms, pitch, wav)).await.unwrap_or_else(|_| {
        // The detector's thread died: go by the level and pitch alone.
        let ears = hearing::Ears { loud_ms, pitch, detector_ms: None };
        Listened { ears, verdict: hearing::judge(ears), wav: spare }
    })
}

/// The request for audio heard as `heard`: how much of the answer to
/// believe, and what this dictation is known to be in.
pub(super) fn ask_for<'a>(ears: hearing::Ears, verdict: hearing::Verdict, before: Option<&'a str>, said: Option<&'a str>, tongue: &'a hearing::Tongue) -> pipeline::Ask<'a> {
    pipeline::Ask {
        before,
        said,
        voiced_ms: Some(ears.loud_ms),
        talk_ms: ears.detector_ms,
        pitch: ears.pitch,
        care: ears.care(verdict),
        tongue: Some(tongue),
    }
}

/// A whole recording as CommaBird's ears heard it, to send in place of its
/// pieces (there were none, or one failed). `heard`: the verdict when it
/// was reached already. `None` when nobody talked in it.
pub(super) async fn whole_to_send(captured: &audio::Captured, floor: f32, heard: Option<Listened>) -> Option<Listened> {
    let heard = match heard {
        Some(h) => h,
        None => listen_apart(&captured.raw, captured.rate, floor, captured.wav.clone()).await,
    };
    if !heard.verdict.sent() {
        diag::log(&format!("nothing said: {} in {} ms, not sent", heard.ears.describe(), captured.duration_ms));
        return None;
    }
    Some(heard)
}

/// Quiet worth cutting off before sending: even a fraction of a second
/// before the first word is where Whisper reads its prompt back (Dec 11).
const VAD_MIN_CUT: usize = 3_200; // 0.2 s

/// A 16 kHz WAV cut down to its talking (see dsp::keep_spans), when that
/// takes off at least VAD_MIN_CUT; otherwise `None` (send it as it is).
fn trimmed_wav(pcm16: &[f32], spans: &[(usize, usize)]) -> Option<Vec<u8>> {
    if spans.is_empty() {
        return None;
    }
    let kept = dsp::keep_spans(pcm16, spans, VAD_GAP);
    (kept.len() + VAD_MIN_CUT <= pcm16.len()).then(|| {
        diag::log(&format!("voice detector: sent {} of {} ms (the rest was quiet)", kept.len() / 16, pcm16.len() / 16));
        dsp::wav_of(&kept)
    })
}

/// Learns the room's level from a finished recording, whose own level is `own`.
pub(super) fn learn_room(captured: &audio::Captured, own: f32, mic: &str) {
    let mut r = ROOM.lock();
    if r.0 != mic {
        *r = (mic.to_string(), 0.0);
    }
    r.1 = dsp::remember_floor(r.1, own, captured.duration_ms);
}

/// `CommaBird --commabird-hearing-check <models folder> <16 kHz WAV>...`: what
/// CommaBird's own ears make of saved recordings (see hearing.rs), each as a
/// whole and cut into pieces the way a dictation is while it goes on. Says
/// what would go to a speech model and what would not. Nothing is sent
/// anywhere and no speech model is needed, only the voice detector in the
/// models folder. The kept dictations (the `dictations` folder) work as
/// input. They were turned up as a whole when kept, and a piece from the
/// microphone is turned up on its own, so each piece is judged twice: as
/// kept, and turned up once more (up to 6x: more than the app ever does).
pub(crate) fn hearing_check(args: &[String]) -> ! {
    let (folder, files) = match args {
        [d, files @ ..] if !files.is_empty() => (d, files),
        _ => {
            eprintln!("usage: --commabird-hearing-check <models folder> <16 kHz wav>...");
            std::process::exit(2)
        }
    };
    local::init(PathBuf::from(folder));
    if local::vad_path().is_none() {
        println!("no voice detector in {folder}: going by level and pitch alone");
    }
    let rate = dsp::TARGET_RATE;
    let what = |v: hearing::Verdict| match v {
        hearing::Verdict::Quiet => "NOT SENT",
        hearing::Verdict::Doubt => "sent bare, only a sentence kept",
        hearing::Verdict::Unsure => "sent bare (no hints)",
        hearing::Verdict::Talk => "sent with hints",
    };
    let at_s = |n: usize| n as f32 / rate as f32;
    for f in files {
        let pcm = dsp::wav_samples(&std::fs::read(f).unwrap_or_default());
        println!("{f}: {:.1} s", at_s(pcm.len()));
        let whole = listen(&pcm, rate, dsp::noise_floor(&pcm, rate), dsp::wav_of(&pcm));
        println!("  whole: {} -> {}, {} of {} ms", whole.ears.describe(), what(whole.verdict), dsp::wav_len(&whole.wav) / 16, pcm.len() / 16);
        for (name, min_s, force_s) in [("typed as you talk", LIVE_MIN_S, LIVE_FORCE_S), ("cut at pauses", CHUNK_MIN_S, CHUNK_FORCE_S)] {
            println!("  {name} (pieces of {min_s} s or more):");
            // A piece from `from` to `to`, judged as kept and turned up.
            let judge_piece = |from: usize, to: usize, floor: f32, label: &str| {
                let piece = &pcm[from..to];
                let kept = listen(piece, rate, floor, dsp::wav_of(piece));
                let up = listen(piece, rate, floor, dsp::to_wav(piece, rate));
                let (a, b) = (kept.ears.in_passing(), up.ears.in_passing());
                println!(
                    "    {label}{:.1} to {:.1} s: {} -> {}{}",
                    at_s(from),
                    at_s(to),
                    kept.ears.describe(),
                    what(a),
                    if a == b { String::new() } else { format!("; turned up, {} ms to the detector -> {}", up.ears.detector_ms.unwrap_or(0), what(b)) }
                );
                (a.sent() as usize, b.sent() as usize)
            };
            let (mut cut, mut floor, mut pieces, mut sent) = (0usize, 0f32, 0usize, (0usize, 0usize));
            // The chunker looks every 300 ms at everything since its last cut.
            let step = rate as usize * 3 / 10;
            let mut end = step.min(pcm.len());
            loop {
                let pending = &pcm[cut..end];
                floor = dsp::learn_floor(floor, pending, rate);
                if let dsp::Step::Cut { at, speech } = dsp::next_step(pending, rate, min_s, force_s, floor) {
                    pieces += 1;
                    if speech {
                        let s = judge_piece(cut, cut + at, floor, "");
                        sent = (sent.0 + s.0, sent.1 + s.1);
                    } else {
                        println!("    {:.1} to {:.1} s: no louder than the room -> NOT SENT", at_s(cut), at_s(cut + at));
                    }
                    cut += at;
                }
                if end >= pcm.len() {
                    break;
                }
                end = (end + step).min(pcm.len());
            }
            if sent.0 == 0 && sent.1 == 0 {
                println!("    no piece sent: the recording goes as a whole (above)");
                continue;
            }
            if dsp::tail_worth_sending(&pcm[cut..], rate, floor) {
                let s = judge_piece(cut, pcm.len(), floor, "last piece, ");
                sent = (sent.0 + s.0, sent.1 + s.1);
            } else {
                println!("    last piece, {:.1} to {:.1} s: no louder than the room -> NOT SENT", at_s(cut), at_s(pcm.len()));
            }
            println!("    {} of {} pieces sent ({} turned up)", sent.0, pieces + 1, sent.1);
        }
    }
    engine::done(0)
}
