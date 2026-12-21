//! Pure audio math: levels, pauses, speech detection, resampling and WAV
//! encoding. No microphone or platform code here, so it can be tested on
//! any machine (see apps/desktop/engine-tests).

pub const TARGET_RATE: u32 = 16_000;

/// 16 kHz mono 16-bit WAV, gain-normalized, ready to upload.
pub fn to_wav(raw: &[f32], rate: u32) -> Vec<u8> {
    let mut mono16 = resample(raw, rate, TARGET_RATE);
    normalize(&mut mono16);
    encode_wav(&mono16, TARGET_RATE)
}

/// RMS of a slice of samples.
pub fn rms(s: &[f32]) -> f32 {
    if s.is_empty() {
        return 0.0;
    }
    (s.iter().map(|v| v * v).sum::<f32>() / s.len() as f32).sqrt()
}

/// Where to split a long recording while the user is still talking: the
/// middle of the quietest stretch near the end, if it is a real pause.
/// `pending` is everything since the last cut; `floor` is the room's noise
/// level (see [`noise_floor`]). Returns an offset into `pending`.
pub fn find_pause(pending: &[f32], rate: u32, min_len_s: f32, force_len_s: f32, floor: f32) -> Option<usize> {
    let rate = rate as usize;
    if pending.len() < (min_len_s * rate as f32) as usize {
        return None;
    }
    let win = rate / 10; // 100 ms windows
    // Look at the last 3 seconds, but keep at least 1/4 second after the cut
    // out of reach so we never split a word that is still being spoken.
    let search_start = pending.len().saturating_sub(rate * 3);
    let search_end = pending.len().saturating_sub(rate / 4);
    let speech = rms(pending);
    let mut best: Option<(usize, f32)> = None;
    let mut i = search_start;
    while i + win * 4 <= search_end {
        // A pause = 400 ms that are all quiet.
        let level = (0..4).map(|k| rms(&pending[i + k * win..i + (k + 1) * win])).fold(0f32, f32::max);
        if best.map(|(_, b)| level < b).unwrap_or(true) {
            best = Some((i + win * 2, level));
        }
        i += win;
    }
    let (center, level) = best?;
    // Cut in the quietest 50 ms of that stretch, so a short gap between two
    // words is hit exactly instead of cutting through the word next to it.
    let slot = (rate / 20).max(1);
    let from = center.saturating_sub(win * 2);
    let to = (center + win * 2).min(pending.len());
    let at = (from..to.saturating_sub(slot))
        .step_by(slot / 2)
        .min_by(|a, b| rms(&pending[*a..*a + slot]).partial_cmp(&rms(&pending[*b..*b + slot])).unwrap_or(std::cmp::Ordering::Equal))
        .map(|i| i + slot / 2)
        .unwrap_or(center);
    // Quiet relative to this speaker and this room, never an absolute level:
    // a soft voice on a quiet mic is still speech.
    let quiet = level < (speech * 0.3).max(floor * 1.5);
    let forced = pending.len() >= (force_len_s * rate as f32) as usize;
    if quiet || forced {
        Some(at)
    } else {
        None
    }
}

/// The room's background level: the quietest tenth of 100 ms windows.
/// Ignore digital silence. For a sub-second word, a 20 ms edge can
/// capture background that a full window would average into the voice.
pub fn noise_floor(s: &[f32], rate: u32) -> f32 {
    let win = (rate as usize / 10).max(1);
    let mut levels: Vec<f32> = s.chunks(win).filter(|c| c.len() == win).map(rms).filter(|l| *l > 1e-6).collect();
    if levels.is_empty() {
        return 0.0;
    }
    levels.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let floor = levels[levels.len() / 10];
    // A short word can fill every complete window. If a quieter edge
    // reveals a steady vowel, use it as the room estimate. Never infer
    // the room level from a single sample or a digital zero.
    if s.len() >= 2 * win && s.len() < rate as usize {
        let edge = (rate as usize / 50).max(1);
        let quiet = [rms(&s[..edge]), rms(&s[s.len() - edge..])].into_iter()
            .filter(|&level| level > 1e-6).fold(floor, f32::min);
        if voice_threshold(quiet) < floor && talk_ms(s, rate, quiet, 75) >= 75 {
            return quiet;
        }
    }
    floor
}

/// The level above which a 100 ms window counts as someone talking: just
/// above the room's own steady noise (whose windows sit within a few
/// percent of the floor). The absolute minimum (about -74 dBFS) only matters
/// for a mic that delivers perfect digital silence between words.
pub fn voice_threshold(floor: f32) -> f32 {
    (floor * 1.6).max(0.0002)
}

/// How much of `s` sounds like someone talking, in milliseconds.
pub fn voiced_ms(s: &[f32], rate: u32, floor: f32) -> u32 {
    let win = (rate as usize / 10).max(1);
    let thr = voice_threshold(floor);
    s.chunks(win).filter(|c| rms(c) > thr).count() as u32 * 100
}

/// Below this much talking in a whole recording (not a single 100 ms window
/// above the room's noise), nothing was said. A lone window can be a short
/// "yes" in a noisy room, so it still goes out; a key click that gets through
/// this way goes without the spelling hints unless [`heard_talking`] hears a
/// voice, so the model has no list to read back.
pub const MIN_TALK_MS: u32 = 100;

/// Whether a stretch of audio has any speech in it worth transcribing.
/// Deliberately generous: sending a silent piece costs a fraction of a cent,
/// dropping a spoken one loses the user's words.
pub fn has_speech(s: &[f32], rate: u32, floor: f32) -> bool {
    voiced_ms(s, rate, floor) >= 100
}

const PITCH_RATE: u32 = 4_000;
/// Pitch frames: 50 ms long, every 25 ms.
const FRAME: usize = (PITCH_RATE / 20) as usize;
const HOP: usize = FRAME / 2;

/// The pitch period (in samples at 4 kHz) a 50 ms frame repeats at, if it
/// clearly repeats at a voice's pitch: the vocal cords' pattern between about
/// 70 and 400 Hz. Hiss, rumble and a click don't repeat like that.
fn frame_pitch(y: &[f32], min_r: f32) -> Option<usize> {
    let n = y.len();
    let (min_lag, max_lag) = ((PITCH_RATE / 400) as usize, (PITCH_RATE / 70) as usize);
    let corr = |lag: usize| -> f32 {
        let (mut xy, mut xx, mut yy) = (0f32, 0f32, 0f32);
        for i in 0..n - lag {
            xy += y[i] * y[i + lag];
            xx += y[i] * y[i];
            yy += y[i + lag] * y[i + lag];
        }
        if xx <= 0.0 || yy <= 0.0 {
            0.0
        } else {
            xy / (xx * yy).sqrt()
        }
    };
    let r: Vec<f32> = (min_lag - 1..=max_lag + 1).map(corr).collect();
    // Peaks strictly inside the range (a value that only falls away from the
    // shortest lag is smoothness, not a pitch), each standing well above the
    // dip before it. A voice also peaks at two and three periods, so take
    // the shortest lag that is nearly as strong as the best.
    let peaks: Vec<(usize, f32)> = (1..r.len() - 1)
        .filter(|&k| r[k] >= r[k - 1] && r[k] >= r[k + 1])
        .filter(|&k| r[k] - r[..k].iter().cloned().fold(f32::MAX, f32::min) >= 0.2)
        .map(|k| (k + min_lag - 1, r[k]))
        .collect();
    let best = peaks.iter().map(|p| p.1).fold(0f32, f32::max);
    if best < min_r {
        return None;
    }
    peaks.iter().find(|p| p.1 >= best * 0.85).map(|p| p.0)
}

/// How much of `s` sounds like a voice, in milliseconds: stretches above the
/// room's noise that hold a steady pitch for at least 75 ms (a vowel). Room
/// noise, a fan, a mic's automatic gain pumping up the hiss, breathing and
/// key clicks have no such pitch, however loud they get, while every spoken
/// word has vowels that do. Stops counting at `enough`, so a yes/no question
/// about a long recording stays quick.
pub fn talk_ms(s: &[f32], rate: u32, floor: f32, enough: u32) -> u32 {
    talk_ms_with(s, rate, floor, enough, PitchRule { min_r: 0.55, min_run: 3, min_band: 0.0 })
}

/// A second opinion only when the detector ran and found no speech. A
/// loud swell of hiss can satisfy the whisper check, and keys can ring at
/// a steady pitch briefly. Look for at least 200 ms of clearer, longer
/// runs (four 25 ms hops) covering at least an eighth of the loud audio.
/// Measure the floor on these same normalized samples.
pub fn sustained_pitch(pcm16: &[f32], loud_ms: u32) -> bool {
    let enough = loud_ms.div_ceil(8).max(200);
    let floor = noise_floor(pcm16, TARGET_RATE);
    let rule = PitchRule { min_r: 0.65, min_run: 4, min_band: 0.70 };
    if talk_ms_with(pcm16, TARGET_RATE, floor, enough, rule) < enough {
        return false;
    }
    // A tap through the mic filter can ring at a steady pitch. Require
    // 100 ms of continuous energy within 20 dB of the local peak. Use
    // overlapping seconds so one loud click cannot mask a later word.
    let second = TARGET_RATE as usize;
    let threshold = voice_threshold(floor);
    (0..pcm16.len()).step_by(second / 2).any(|start| {
        let part = &pcm16[start..(start + second).min(pcm16.len())];
        let frames = part.chunks_exact(second / 100).map(rms);
        let peak = frames.clone().fold(0.0_f32, f32::max);
        let minimum = threshold.max(peak * 0.1);
        let mut run = 0;
        frames.into_iter().any(|level| {
            run = if level > minimum { run + 1 } else { 0 };
            run >= 10
        })
    })
}

struct PitchRule {
    /// How clearly a frame must repeat, and for how many frames in a row.
    min_r: f32,
    min_run: u32,
    /// Minimum fraction of the original RMS left after smoothing. When
    /// overriding a silent detector, about half the power must remain. This
    /// rules out a ringing key whose faint low harmonics resemble a vowel.
    min_band: f32,
}

fn talk_ms_with(s: &[f32], rate: u32, floor: f32, enough: u32, rule: PitchRule) -> u32 {
    let PitchRule { min_r, min_run, min_band } = rule;
    let x = resample(s, rate, PITCH_RATE);
    if x.len() < FRAME {
        return 0;
    }
    // Keep the voice's band: smooth away hiss above ~1 kHz, then lift the
    // slow swings of rumble out.
    let smooth: Vec<f32> = x.windows(2).map(|p| 0.5 * (p[0] + p[1])).collect();
    let y: Vec<f32> = smooth.windows(2).map(|p| p[1] - 0.8 * p[0]).collect();
    let thr = voice_threshold(floor);
    let per = rate as f64 / PITCH_RATE as f64;
    let mut ms = 0u32;
    let (mut run, mut last): (u32, Option<usize>) = (0, None);
    let mut i = 0;
    while i + FRAME <= y.len() {
        let a = ((i as f64) * per) as usize;
        let b = (((i + FRAME) as f64) * per) as usize;
        let level = rms(&s[a.min(s.len())..b.min(s.len())]);
        let voiced = level > thr && (min_band == 0.0 || rms(&smooth[i..i + FRAME]) >= level * min_band);
        let lag = if voiced { frame_pitch(&y[i..i + FRAME], min_r) } else { None };
        match (lag, last) {
            // The same pitch as the frame before, give or take 15%.
            (Some(l), Some(p)) if l.abs_diff(p) * 100 <= p.max(l) * 15 => run += 1,
            (Some(_), _) => run = 1,
            (None, _) => run = 0,
        }
        last = lag;
        if run == min_run {
            ms += 25 * min_run;
        } else if run > min_run {
            ms += 25;
        }
        if ms >= enough {
            break;
        }
        i += HOP;
    }
    ms
}

/// Whether a voice can be heard in `s`, so a speech model may be given the
/// spelling hints with it. On silence with a key click or a mic's hiss, a
/// model given hints reads them back. One vowel is enough
/// (a quick "yes"), and loud, sustained sound without a pitch (a whisper)
/// counts too. The final decision also uses the speech detector, when
/// available (see dictation/listening.rs and hearing.rs).
pub fn heard_talking(s: &[f32], rate: u32, floor: f32) -> bool {
    if voiced_ms(s, rate, floor) < MIN_TALK_MS {
        return false;
    }
    if talk_ms(s, rate, floor, 75) >= 75 {
        return true;
    }
    let win = (rate as usize / 10).max(1);
    let loud = (floor * 12.0).max(0.002);
    s.chunks(win).filter(|c| c.len() == win && rms(c) > loud).count() >= 4
}

/// The background level to judge a recording against: its own (its quietest
/// tenth), or the room's level heard in earlier recordings when that is
/// lower. A short dictation that is talking from start to end has no quiet
/// tenth, so its own "floor" is a soft word, and most of the talking would
/// hide under it: CommaBird then thought 12 spoken words were made up.
pub fn room_floor(own: f32, remembered: f32) -> f32 {
    match (own > 0.0, remembered > 0.0) {
        (true, true) => own.min(remembered),
        (false, true) => remembered,
        _ => own,
    }
}

/// The room's level to remember after a recording of `ms` milliseconds whose
/// own floor was `own`: the lower of the two, allowed to rise by a quarter
/// per recording, so a noisier room is learned within a few dictations.
/// Recordings under a second are too short to say.
pub fn remember_floor(remembered: f32, own: f32, ms: u64) -> f32 {
    if own <= 0.0 || ms < 1000 {
        return remembered;
    }
    if remembered <= 0.0 {
        return own;
    }
    own.min(remembered * 1.25)
}

/// Updates the running background-level estimate with the audio since the
/// last cut (once there's a second of it). The quietest level seen wins.
pub fn learn_floor(current: f32, pending: &[f32], rate: u32) -> f32 {
    if pending.len() < rate as usize {
        return current;
    }
    let f = noise_floor(pending, rate);
    match (current > 0.0, f > 0.0) {
        (true, true) => current.min(f),
        (false, true) => f,
        _ => current,
    }
}

/// Whether the audio after the last cut, when recording stops, is worth
/// transcribing (it usually holds the last words).
pub fn tail_worth_sending(tail: &[f32], rate: u32, floor: f32) -> bool {
    tail.len() > rate as usize / 5 && has_speech(tail, rate, floor)
}

/// What the live chunker should do with the audio since the last cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Keep listening.
    Wait,
    /// Cut here; `speech` says whether the piece is worth transcribing.
    Cut { at: usize, speech: bool },
}

pub fn next_step(pending: &[f32], rate: u32, min_len_s: f32, force_len_s: f32, floor: f32) -> Step {
    if pending.len() < (min_len_s * rate as f32) as usize {
        return Step::Wait;
    }
    match find_pause(pending, rate, min_len_s, force_len_s, floor) {
        Some(at) => Step::Cut { at, speech: has_speech(&pending[..at], rate, floor) },
        None => Step::Wait,
    }
}

/// Box-filtered decimation: averages the source samples that fall in each
/// output slot, which doubles as a cheap anti-aliasing filter for speech.
pub fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || input.is_empty() {
        return input.to_vec();
    }
    let ratio = from as f64 / to as f64;
    let out_len = (input.len() as f64 / ratio).floor() as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let start = (i as f64 * ratio) as usize;
        let end = (((i + 1) as f64 * ratio) as usize).clamp(start + 1, input.len());
        let slice = &input[start..end];
        out.push(slice.iter().sum::<f32>() / slice.len() as f32);
    }
    out
}

/// Lift quiet microphones so speech models hear them clearly (up to 6x).
fn normalize(s: &mut [f32]) {
    let peak = s.iter().fold(0f32, |m, v| m.max(v.abs()));
    if peak <= 0.0001 {
        return;
    }
    let gain = (0.85 / peak).min(6.0);
    if gain > 1.05 {
        for v in s.iter_mut() {
            *v *= gain;
        }
    }
}

/// 16 kHz mono samples as a WAV, as they are (no gain change).
pub fn wav_of(samples: &[f32]) -> Vec<u8> {
    encode_wav(samples, TARGET_RATE)
}

/// A mono 16-bit WAV (what [`to_wav`] writes, or any tool's) back to samples:
/// reads the `data` chunk wherever it sits.
pub fn wav_samples(wav: &[u8]) -> Vec<f32> {
    wav_data(wav).chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect()
}

/// How many samples a mono 16-bit WAV holds, without decoding them.
pub fn wav_len(wav: &[u8]) -> usize {
    wav_data(wav).len() / 2
}

/// The bytes of a WAV's `data` chunk, wherever it sits.
fn wav_data(wav: &[u8]) -> &[u8] {
    wav_chunk(wav, b"data").unwrap_or_else(|| wav.get(44..).unwrap_or(&[]))
}

/// Replays accept external WAVs. A different rate or channel count
/// changes what the detector hears, even if the bytes are decodable.
pub fn is_mono16_wav(wav: &[u8]) -> bool {
    if !wav.starts_with(b"RIFF") || wav.get(8..12) != Some(b"WAVE") {
        return false;
    }
    let Some(fmt) = wav_chunk(wav, b"fmt ") else { return false };
    fmt.starts_with(&[1, 0, 1, 0]) // PCM, one channel
        && fmt.get(4..8) == Some(&TARGET_RATE.to_le_bytes()[..])
        && fmt.get(12..16) == Some(&[2, 0, 16, 0]) // 2 bytes per frame, 16 bits
        && wav_chunk(wav, b"data").is_some_and(|pcm| !pcm.is_empty() && pcm.len() % 2 == 0)
}

fn wav_chunk<'a>(wav: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    let mut i: usize = 12;
    while i.saturating_add(8) <= wav.len() {
        let len = u32::from_le_bytes([wav[i + 4], wav[i + 5], wav[i + 6], wav[i + 7]]) as usize;
        if &wav[i..i + 4] == kind {
            let end = (i + 8).saturating_add(len).min(wav.len());
            return Some(&wav[i + 8..end]);
        }
        i = i.saturating_add(8).saturating_add(len).saturating_add(len & 1);
    }
    None
}

/// The voice detector's speech segments (sample offsets) turned into what to
/// keep of a recording `len` samples long: each segment widened by `pad` on
/// both sides (so no word's edge is lost), and joined to the next one when
/// the quiet between them is under `join`.
pub fn speech_spans(segments: &[(usize, usize)], len: usize, pad: usize, join: usize) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    for &(a, b) in segments {
        let (a, b) = (a.saturating_sub(pad), (b + pad).min(len));
        if a >= b {
            continue;
        }
        match out.last_mut() {
            Some(last) if a <= last.1 + join => last.1 = last.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

/// The recording with only the talking: leading and trailing quiet cut, and
/// each long quiet between spans shortened to `gap` samples (its own first
/// and last halves, so the room sound stays continuous). Speech models make
/// words up in long silences, most often at the end of a recording.
pub fn keep_spans(pcm: &[f32], spans: &[(usize, usize)], gap: usize) -> Vec<f32> {
    let mut out = Vec::with_capacity(pcm.len());
    for (i, &(a, b)) in spans.iter().enumerate() {
        let (a, b) = (a.min(pcm.len()), b.min(pcm.len()));
        if i > 0 {
            let prev = spans[i - 1].1.min(pcm.len());
            let quiet = a.saturating_sub(prev);
            let half = (gap / 2).min(quiet / 2);
            out.extend_from_slice(&pcm[prev..prev + half]);
            out.extend_from_slice(&pcm[a - half..a]);
        }
        out.extend_from_slice(&pcm[a..b]);
    }
    out
}

/// How much of a recording the detector heard as talking, in milliseconds.
pub fn spans_ms(spans: &[(usize, usize)]) -> u32 {
    (spans.iter().map(|(a, b)| b.saturating_sub(*a)).sum::<usize>() as u64 * 1000 / TARGET_RATE as u64) as u32
}

fn encode_wav(samples: &[f32], rate: u32) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for v in samples {
        let s = (v.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 100 ms windows at the given levels, as a 16 kHz recording.
    fn windows(levels: &[f32]) -> Vec<f32> {
        levels
            .iter()
            .flat_map(|&l| (0..1600).map(move |i| if i % 2 == 0 { l } else { -l }))
            .collect()
    }

    #[test]
    fn short_dense_dictation_is_judged_against_the_room() {
        // 1.3 s of talking from start to end, a little softer in places,
        // in a room whose own level (heard earlier) is far below it.
        let talk = windows(&[0.020, 0.030, 0.025, 0.040, 0.022, 0.035, 0.030, 0.021, 0.038, 0.027, 0.033, 0.024, 0.029]);
        let own = noise_floor(&talk, 16_000);
        // Against its own quietest tenth, most of the talking disappears.
        assert!(voiced_ms(&talk, 16_000, own) < 700);
        // Against the room, all of it counts.
        let room = room_floor(own, 0.0008);
        assert_eq!(room, 0.0008);
        assert_eq!(voiced_ms(&talk, 16_000, room), 1300);
        // Nothing remembered yet: the recording's own level.
        assert_eq!(room_floor(own, 0.0), own);
    }

    #[test]
    fn remembers_the_room_and_follows_it_up_slowly() {
        assert_eq!(remember_floor(0.0, 0.001, 3000), 0.001);
        // Too short to tell, or nothing measured: unchanged.
        assert_eq!(remember_floor(0.001, 0.0005, 600), 0.001);
        assert_eq!(remember_floor(0.001, 0.0, 3000), 0.001);
        // Quieter: taken at once. Louder: a quarter at a time.
        assert_eq!(remember_floor(0.001, 0.0005, 3000), 0.0005);
        assert!((remember_floor(0.001, 0.01, 3000) - 0.00125).abs() < 1e-9);
    }

    #[test]
    fn reads_wav_data_wherever_it_sits() {
        let wav = wav_of(&[0.5, -0.25]);
        let back = wav_samples(&wav);
        assert!((back[0] - 0.5).abs() < 1e-3 && (back[1] + 0.25).abs() < 1e-3);
        // A tool's WAV with an extra chunk before the data (macOS afconvert's FLLR).
        let mut odd = wav[..36].to_vec();
        odd.extend_from_slice(b"FLLR");
        odd.extend_from_slice(&3u32.to_le_bytes());
        odd.extend_from_slice(&[0, 0, 0, 0]);
        odd.extend_from_slice(&wav[36..]);
        assert_eq!(wav_samples(&odd).len(), 2);
        assert_eq!(wav_len(&odd), 2);
    }

    #[test]
    fn speech_spans_pad_and_join() {
        // Two words 0.2 s apart join; one 3 s later stays apart.
        let s = speech_spans(&[(16_000, 24_000), (27_200, 32_000), (80_000, 90_000)], 100_000, 4_800, 16_000);
        assert_eq!(s, vec![(11_200, 36_800), (75_200, 94_800)]);
        // Padding stops at the ends of the recording.
        assert_eq!(speech_spans(&[(1_000, 99_000)], 100_000, 4_800, 0), vec![(0, 100_000)]);
        assert!(speech_spans(&[], 100_000, 4_800, 0).is_empty());
    }

    #[test]
    fn keeps_only_the_talking() {
        let pcm: Vec<f32> = (0..100_000).map(|i| i as f32).collect();
        let kept = keep_spans(&pcm, &[(10_000, 20_000), (60_000, 70_000)], 8_000);
        // 10k + 8k of the quiet between + 10k.
        assert_eq!(kept.len(), 28_000);
        assert_eq!(kept[0], 10_000.0);
        assert_eq!(kept[10_000], 20_000.0); // the quiet's first half...
        assert_eq!(kept[14_000], 56_000.0); // ...then its last half
        assert_eq!(kept[18_000], 60_000.0);
        // A short quiet is kept whole.
        assert_eq!(keep_spans(&pcm, &[(0, 10), (14, 20)], 8_000).len(), 20);
        assert_eq!(spans_ms(&[(0, 16_000), (32_000, 40_000)]), 1_500);
    }

    #[test]
    fn resamples_48k_to_16k() {
        let input = vec![0.5f32; 48_000];
        let out = resample(&input, 48_000, 16_000);
        assert_eq!(out.len(), 16_000);
        assert!((out[100] - 0.5).abs() < 1e-6);
    }

    #[test]
    fn finds_pause_between_phrases() {
        let rate = 1000;
        let mut s = vec![0.2f32; 12_000];
        // a 600 ms pause ending 1 s before the end
        for v in &mut s[10_400..11_000] {
            *v = 0.0;
        }
        let at = find_pause(&s, rate, 10.0, 40.0, 0.0).expect("pause");
        assert!((10_400..11_000).contains(&at), "cut at {at}");
        assert!(find_pause(&vec![0.2f32; 12_000], rate, 10.0, 40.0, 0.0).is_none());
        assert!(find_pause(&s[..5_000], rate, 10.0, 40.0, 0.0).is_none());
    }

    #[test]
    fn replay_requires_mono_pcm16_at_the_engine_rate() {
        let wav = wav_of(&[0.2; 480]);
        assert!(is_mono16_wav(&wav));
        for index in [0, 8, 20, 22, 24, 32, 34, 36] {
            let mut wrong = wav.clone();
            wrong[index] ^= 1;
            assert!(!is_mono16_wav(&wrong));
        }
        assert!(!is_mono16_wav(&wav[..42]));
        assert!(!is_mono16_wav(&wav[..45]));
    }

    #[test]
    fn wav_header_is_valid() {
        let wav = encode_wav(&[0.0; 160], 16_000);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(wav.len(), 44 + 320);
    }
}
