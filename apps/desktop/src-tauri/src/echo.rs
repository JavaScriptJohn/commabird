//! Takes the other side's voice out of the mic on a call played on
//! speakers: the computer's sound is what the speakers play, so an echo
//! canceller (WebRTC's AEC3, in pure Rust: the sonora crate, BSD) learns how
//! it reaches the mic and subtracts it, leaving your own voice. On
//! headphones there's nothing to subtract and the mic passes through.
//!
//! Both tracks arrive at 16 kHz in chunks of any size, on the same clock;
//! they're paired up in 10 ms frames. The word-overlap check in calllines.rs
//! still runs after, for whatever echo is left.
//!
//! Platform-free: engine-tests runs it.

use sonora::config::{EchoCanceller as Aec, NoiseSuppression, NoiseSuppressionLevel, TransparentModeType};
use sonora::{AudioProcessing, Config, StreamConfig};

const RATE: usize = 16_000;
const FRAME: usize = RATE / 100;
/// Mic audio waits at most this long for the computer's sound to catch up;
/// past it, the mic goes on as if the computer were quiet.
const MAX_WAIT: usize = RATE;

pub struct EchoCanceller {
    apm: AudioProcessing,
    me: Vec<f32>,
    them: Vec<f32>,
    /// Mic frames processed, and how many of them had the other side to
    /// cancel (for the log).
    frames: u64,
    paired: u64,
}

impl Default for EchoCanceller {
    fn default() -> Self {
        Self::new()
    }
}

impl EchoCanceller {
    pub fn new() -> Self {
        Self::build(true)
    }

    /// For a mic that has been through [`HighPass`] already (dictation): the
    /// canceller's own copy of that filter would only filter it twice.
    pub fn for_filtered_mic() -> Self {
        Self::build(false)
    }

    /// For a recorded call's mic: the other side's voice taken out when the
    /// computer's sound is recorded (`them`), and the room's steady noise
    /// (a fan, a hum, hiss) turned down either way.
    pub fn for_call(them: bool) -> Self {
        Self::configured(them, true, Some(NoiseSuppressionLevel::Moderate))
    }

    fn build(high_pass: bool) -> Self {
        Self::configured(true, high_pass, None)
    }

    fn configured(cancel: bool, high_pass: bool, noise: Option<NoiseSuppressionLevel>) -> Self {
        let config = Config {
            echo_canceller: cancel.then_some(Aec {
                transparent_mode: TransparentModeType::Hmm,
                enforce_high_pass_filtering: high_pass,
            }),
            high_pass_filter: (!cancel && high_pass).then(Default::default),
            noise_suppression: noise.map(|level| NoiseSuppression { level, ..Default::default() }),
            ..Default::default()
        };
        let stream = StreamConfig::new(RATE as u32, 1);
        let mut apm = AudioProcessing::builder().config(config).capture_config(stream).render_config(stream).build();
        // Both tracks are recorded on one clock; the canceller finds the
        // speakers-to-mic delay itself.
        let _ = apm.set_stream_delay_ms(0);
        EchoCanceller { apm, me: Vec::new(), them: Vec::new(), frames: 0, paired: 0 }
    }

    /// Adds both tracks' new audio and returns the mic's, with the other
    /// side's voice taken out, as far as both tracks have come.
    pub fn process(&mut self, me: &[f32], them: &[f32]) -> Vec<f32> {
        // Taken out while the frames run, so each frame is read in place.
        let mut mine = std::mem::take(&mut self.me);
        let mut theirs = std::mem::take(&mut self.them);
        mine.extend_from_slice(me);
        theirs.extend_from_slice(them);
        let mut out = Vec::with_capacity(mine.len());
        let mut at = 0;
        let mut th = 0;
        while mine.len() - at >= FRAME {
            let waiting = mine.len() - at;
            let far = if theirs.len() - th >= FRAME {
                th += FRAME;
                Some(&theirs[th - FRAME..th])
            } else if waiting > MAX_WAIT {
                None
            } else {
                break;
            };
            self.frame(&mine[at..at + FRAME], far, &mut out);
            at += FRAME;
        }
        mine.drain(..at);
        theirs.drain(..th);
        // The computer's sound far ahead of the mic (the mic stalled): let
        // it go rather than pair it with the wrong moment.
        if theirs.len() > mine.len() + MAX_WAIT {
            let extra = theirs.len() - mine.len();
            theirs.drain(..extra);
        }
        self.me = mine;
        self.them = theirs;
        out
    }

    /// The mic's last samples, at the end of the recording.
    pub fn finish(&mut self) -> Vec<f32> {
        let rest = std::mem::take(&mut self.me);
        let them = std::mem::take(&mut self.them);
        let mut out = Vec::with_capacity(rest.len() + FRAME);
        for (i, c) in rest.chunks(FRAME).enumerate() {
            let mut near = [0.0f32; FRAME];
            near[..c.len()].copy_from_slice(c);
            let far = them.get(i * FRAME..(i + 1) * FRAME);
            let kept = out.len() + c.len();
            self.frame(&near, far, &mut out);
            out.truncate(kept);
        }
        out
    }

    /// Share of the mic's frames that had the other side's sound to cancel.
    pub fn paired_share(&self) -> f32 {
        if self.frames == 0 {
            0.0
        } else {
            self.paired as f32 / self.frames as f32
        }
    }

    fn frame(&mut self, near: &[f32], far: Option<&[f32]>, out: &mut Vec<f32>) {
        let silence = [0.0f32; FRAME];
        let far = far.unwrap_or(&silence);
        let mut sink = [0.0f32; FRAME];
        let mut clean = [0.0f32; FRAME];
        self.frames += 1;
        if far.iter().any(|v| *v != 0.0) {
            self.paired += 1;
        }
        let ok = self.apm.process_render_f32(&[far], &mut [&mut sink]).is_ok()
            && self.apm.process_capture_f32(&[near], &mut [&mut clean]).is_ok();
        out.extend_from_slice(if ok { &clean } else { near });
    }
}

/// The high-pass filter WebRTC puts in front of its echo canceller (16 kHz,
/// three biquads): takes out a mic's DC offset and mains hum (-45 dB at
/// 60 Hz, -14 dB at 80 Hz, flat from 100 Hz), which a voice doesn't need.
#[allow(clippy::excessive_precision)]
const HIGH_PASS: [([f32; 3], [f32; 2]); 3] = [
    ([0.8773539420715290582, -1.754683920749088077, 0.8773539420715289472], [-1.881687317862849707, 0.8880584644559580410]),
    ([1.0, -1.999810143464515022, 1.0], [-1.976035417167170793, 0.9779708644868606582]),
    ([1.0, -1.999669231394235469, 1.0], [-1.994265767864654482, 0.9954861594635392441]),
];

/// [`HIGH_PASS`] run sample by sample, from the first sample of a recording
/// to the last, so the start of a recording sounds like the rest of it.
pub struct HighPass {
    /// Each biquad's last two inputs and outputs.
    x: [[f32; 2]; 3],
    y: [[f32; 2]; 3],
    primed: bool,
}

impl Default for HighPass {
    fn default() -> Self {
        Self::new()
    }
}

impl HighPass {
    pub fn new() -> Self {
        HighPass { x: [[0.0; 2]; 3], y: [[0.0; 2]; 3], primed: false }
    }

    pub fn process(&mut self, input: &[f32]) -> Vec<f32> {
        if input.is_empty() {
            return Vec::new();
        }
        if !self.primed {
            // As if the mic had been going the way it starts (its level and
            // its slope over the first millisecond) for ever: the filter's
            // answer to that is silence. Started from zero instead, it would
            // answer a mic that rests off zero, or hums, with a thump.
            self.primed = true;
            let head = &input[..input.len().min(16)];
            let n = head.len() as f32;
            let (mid, mean) = ((n - 1.0) / 2.0, head.iter().sum::<f32>() / n);
            let spread: f32 = (0..head.len()).map(|i| (i as f32 - mid).powi(2)).sum();
            let slope = if spread > 0.0 { head.iter().enumerate().map(|(i, v)| (i as f32 - mid) * (v - mean)).sum::<f32>() / spread } else { 0.0 };
            let at = |t: f32| mean + slope * (t - mid);
            self.x[0] = [at(-1.0), at(-2.0)];
        }
        self.run(input)
    }

    fn run(&mut self, input: &[f32]) -> Vec<f32> {
        input
            .iter()
            .map(|&v| {
                let mut v = v;
                for (k, (b, a)) in HIGH_PASS.iter().enumerate() {
                    let [x1, x2] = self.x[k];
                    let [y1, y2] = self.y[k];
                    let y = b[0] * v + b[1] * x1 + b[2] * x2 - a[0] * y1 - a[1] * y2;
                    self.x[k] = [v, x1];
                    self.y[k] = [y, y1];
                    v = y;
                }
                v
            })
            .collect()
    }
}

/// Dictation's mic, made 16 kHz, high-passed and, once the computer's sound
/// is being heard, with that sound taken out: a video playing on the
/// speakers while you dictate shouldn't be what gets typed. Until
/// `hear_computer` the mic goes straight on, so the words never wait for the
/// computer's sound to start.
///
/// The high-pass runs on every sample, before and after the canceller takes
/// over and when it never does (mute while dictating, a Mac that may not
/// hear the computer, a call recording): the canceller would high-pass
/// anyway, and a recording whose first moment kept the mic's hum and offset
/// and whose rest didn't would start louder than its own room. The silence
/// checks took that start for talking and the speech model was handed the
/// spelling hints on silence.
pub struct MicCleaner {
    resampler: crate::callaudio::Resampler,
    high_pass: HighPass,
    ec: Option<EchoCanceller>,
}

impl MicCleaner {
    pub fn new(mic_rate: u32) -> Self {
        MicCleaner { resampler: crate::callaudio::Resampler::new(mic_rate, RATE as u32), high_pass: HighPass::new(), ec: None }
    }

    /// The computer's sound is heard from now on; what `push` gets of it
    /// next started at the same moment as the mic audio it gets next.
    pub fn hear_computer(&mut self) {
        self.ec = Some(EchoCanceller::for_filtered_mic());
    }

    /// Adds the mic's new audio (at its own rate) and the computer's (16 kHz);
    /// returns the mic's at 16 kHz, cleaned as far as both have come.
    pub fn push(&mut self, mic: &[f32], computer: &[f32]) -> Vec<f32> {
        let me = self.high_pass.process(&self.resampler.push(mic));
        match self.ec.as_mut() {
            Some(ec) => ec.process(&me, computer),
            None => me,
        }
    }

    /// What's still held back, at the end of the recording.
    pub fn finish(&mut self) -> Vec<f32> {
        self.ec.as_mut().map(|ec| ec.finish()).unwrap_or_default()
    }

    /// Share of the mic that had the computer's sound to take out, when it
    /// was heard at all.
    pub fn paired_share(&self) -> Option<f32> {
        self.ec.as_ref().map(|ec| ec.paired_share())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: usize = RATE;

    /// Noise shaped like talking: syllables about four times a second.
    fn talk(len: usize, from: usize, to: usize, gain: f32, seed: &mut u32) -> Vec<f32> {
        let mut v = vec![0.0f32; len];
        for (i, x) in v.iter_mut().enumerate().take(to.min(len)).skip(from) {
            *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = (*seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0;
            let t = (i - from) as f32 / S as f32;
            *x = noise * (0.55 + 0.45 * (t * 4.0 * std::f32::consts::TAU).sin()) * 0.15 * gain;
        }
        v
    }

    fn rms(v: &[f32]) -> f32 {
        (v.iter().map(|x| x * x).sum::<f32>() / v.len().max(1) as f32).sqrt()
    }

    /// The speakers' sound reaching the mic: 30 ms late, quieter, with a
    /// little room reflection.
    fn through_room(far: &[f32]) -> Vec<f32> {
        let (d1, d2) = (S * 30 / 1000, S * 55 / 1000);
        (0..far.len())
            .map(|i| {
                let a = if i >= d1 { far[i - d1] * 0.35 } else { 0.0 };
                let b = if i >= d2 { far[i - d2] * 0.12 } else { 0.0 };
                a + b
            })
            .collect()
    }

    fn run(me: &[f32], them: &[f32], chunk: usize) -> Vec<f32> {
        let mut ec = EchoCanceller::new();
        let mut out = Vec::new();
        let mut at = 0;
        while at < me.len() {
            let end = (at + chunk).min(me.len());
            out.extend(ec.process(&me[at..end], &them[at..end]));
            at = end;
        }
        out.extend(ec.finish());
        out
    }

    #[test]
    fn their_voice_is_taken_out_of_the_mic_and_yours_stays() {
        let mut seed = 3u32;
        let len = 30 * S;
        // They talk 1-14 s; you talk 16-24 s.
        let them = talk(len, S, 14 * S, 1.0, &mut seed);
        let mine = talk(len, 16 * S, 24 * S, 1.0, &mut seed);
        let echo = through_room(&them);
        let mic: Vec<f32> = mine.iter().zip(&echo).map(|(a, b)| a + b).collect();
        let out = run(&mic, &them, 4000);
        assert_eq!(out.len(), mic.len());
        // Once it has learned the room (after the first few seconds), their
        // voice on the mic is at least 20 dB quieter.
        let before = rms(&mic[6 * S..14 * S]);
        let after = rms(&out[6 * S..14 * S]);
        let db = 20.0 * (before / after.max(1e-9)).log10();
        assert!(db >= 20.0, "echo only {db:.1} dB quieter");
        // Your own voice comes through within 3 dB.
        let yours = 20.0 * (rms(&out[17 * S..24 * S]) / rms(&mine[17 * S..24 * S])).log10();
        assert!(yours.abs() <= 3.0, "your voice changed by {yours:.1} dB");
    }

    #[test]
    fn on_headphones_the_mic_passes_through() {
        let mut seed = 5u32;
        let len = 20 * S;
        let them = talk(len, S, 10 * S, 1.0, &mut seed);
        let mine = talk(len, 11 * S, 19 * S, 1.0, &mut seed);
        let out = run(&mine, &them, 1234);
        let change = 20.0 * (rms(&out[12 * S..19 * S]) / rms(&mine[12 * S..19 * S])).log10();
        assert!(change.abs() <= 2.0, "your voice changed by {change:.1} dB");
    }

    /// A 16 kHz track as a 48 kHz mic would deliver it.
    fn at_48k(v: &[f32]) -> Vec<f32> {
        v.iter().flat_map(|x| [*x, *x, *x]).collect()
    }

    /// Runs a dictation through MicCleaner in 30 ms pushes, the computer's
    /// sound heard from `heard_from` (16 kHz samples) on.
    fn dictate(mic48: &[f32], them: &[f32], heard_from: usize) -> (Vec<f32>, MicCleaner) {
        let mut mc = MicCleaner::new(48_000);
        let mut out = Vec::new();
        let step = S * 30 / 1000;
        let mut at = 0;
        while at < them.len() {
            let end = (at + step).min(them.len());
            if at >= heard_from && mc.ec.is_none() {
                mc.hear_computer();
            }
            let far = if mc.ec.is_some() { &them[at..end] } else { &[][..] };
            out.extend(mc.push(&mic48[at * 3..end * 3], far));
            at = end;
        }
        out.extend(mc.finish());
        (out, mc)
    }

    #[test]
    fn a_video_on_the_speakers_is_taken_out_of_a_short_dictation() {
        let mut seed = 11u32;
        let len = 6 * S;
        // The video talks the whole time; you start at 4 s.
        let them = talk(len, 0, len, 1.0, &mut seed);
        let mine = talk(len, 4 * S, len, 1.0, &mut seed);
        let echo = through_room(&them);
        let mic: Vec<f32> = mine.iter().zip(&echo).map(|(a, b)| a + b).collect();
        let (out, mc) = dictate(&at_48k(&mic), &them, 0);
        assert_eq!(out.len(), len);
        assert!(mc.paired_share().unwrap() > 0.95);
        // Within a dictation's first seconds the video is already well down.
        let db = 20.0 * (rms(&mic[2 * S..4 * S]) / rms(&out[2 * S..4 * S]).max(1e-9)).log10();
        assert!(db >= 15.0, "video only {db:.1} dB quieter");
        // And you're what's left once you talk.
        let left = rms(&out[4 * S + S / 2..len]) / rms(&mine[4 * S + S / 2..len]);
        assert!(left > 0.5, "your voice dropped to {left:.2}");
    }

    #[test]
    fn the_mic_passes_through_until_the_computers_sound_is_heard() {
        let mut seed = 13u32;
        let len = 5 * S;
        let them = talk(len, 0, len, 1.0, &mut seed);
        let echo = through_room(&them);
        // The computer's sound only starts coming half a second in.
        let (out, _) = dictate(&at_48k(&echo), &them, S / 2);
        assert_eq!(out.len(), len);
        // Before then nothing was held back, and only high-passed.
        let mut hp = HighPass::new();
        let filtered: Vec<f32> = echo.chunks(S * 30 / 1000).flat_map(|c| hp.process(c)).collect();
        let first: f32 = out[..S / 2 - FRAME].iter().zip(&filtered).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
        assert!(first < 1e-4, "{first}");
        let db = 20.0 * (rms(&echo[3 * S..len]) / rms(&out[3 * S..len]).max(1e-9)).log10();
        assert!(db >= 15.0, "video only {db:.1} dB quieter");
    }

    /// Your level over `from..` after cleaning, against what went in (dB).
    fn kept_db(out: &[f32], mine: &[f32], from: usize) -> f32 {
        20.0 * (rms(&out[from..]) / rms(&mine[from..])).log10()
    }

    #[test]
    fn on_headphones_with_a_video_playing_your_voice_stays() {
        let mut seed = 17u32;
        let len = 5 * S;
        // The video plays the whole time; you talk over it from 0.3 s; the
        // mic hears only you.
        let them = talk(len, 0, len, 1.0, &mut seed);
        let mine = talk(len, S * 3 / 10, len, 1.0, &mut seed);
        let (out, _) = dictate(&at_48k(&mine), &them, 0);
        let kept = kept_db(&out, &mine, S / 2);
        assert!(kept.abs() <= 3.0, "your voice changed by {kept:.1} dB");
    }

    #[test]
    fn muted_speakers_leave_your_voice_alone() {
        let mut seed = 19u32;
        let len = 5 * S;
        // "Mute while dictating": the video is heard for 300 ms, then the
        // speakers go quiet while the computer's sound still plays.
        let them = talk(len, 0, len, 1.0, &mut seed);
        let mine = talk(len, S / 2, len, 1.0, &mut seed);
        let mut echo = through_room(&them);
        echo[S * 3 / 10..].iter_mut().for_each(|v| *v = 0.0);
        let mic: Vec<f32> = mine.iter().zip(&echo).map(|(a, b)| a + b).collect();
        let (out, _) = dictate(&at_48k(&mic), &them, 0);
        let kept = kept_db(&out, &mine, S);
        assert!(kept.abs() <= 3.0, "your voice changed by {kept:.1} dB");
    }

    #[test]
    fn without_the_computers_sound_the_mic_is_only_resampled_and_high_passed() {
        // A 440 Hz tone on a mic that sits at +0.1.
        let tone = |n: usize, rate: f32| -> Vec<f32> { (0..n).map(|i| 0.25 * (std::f32::consts::TAU * 440.0 * i as f32 / rate).sin()).collect() };
        let mic: Vec<f32> = tone(48_000, 48_000.0).iter().map(|v| v + 0.1).collect();
        let mut mc = MicCleaner::new(48_000);
        let out = mc.push(&mic, &[]);
        assert_eq!(out.len(), 16_000);
        // The tone is kept, the offset is gone, and there's no click at the start.
        let kept = rms(&out[1600..]) / rms(&tone(16_000, 16_000.0)[1600..]);
        assert!((0.95..1.05).contains(&kept), "tone kept at {kept:.3}");
        let offset = out[1600..].iter().sum::<f32>() / (out.len() - 1600) as f32;
        assert!(offset.abs() < 0.001, "offset {offset}");
        let start = rms(&out[..1600]) / rms(&tone(1600, 16_000.0));
        assert!((0.9..1.1).contains(&start), "the start is at {start:.2}");
        assert!(mc.finish().is_empty());
        assert!(mc.paired_share().is_none());
    }

    #[test]
    fn a_mic_resting_off_zero_starts_without_a_click() {
        // A webcam mic's offset and 60 Hz hum under faint hiss, with nobody
        // talking: the first 100 ms is no louder than the rest.
        let mut seed = 23u32;
        let mic: Vec<f32> = (0..48_000)
            .map(|i| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                let hiss = (seed as f32 / u32::MAX as f32 - 0.5) * 0.0002;
                0.004 + 0.001 * (std::f32::consts::TAU * 60.0 * i as f32 / 48_000.0).sin() + hiss
            })
            .collect();
        let mut mc = MicCleaner::new(48_000);
        let out: Vec<f32> = mic.chunks(1440).flat_map(|c| mc.push(c, &[])).collect();
        let first = rms(&out[..1600]);
        let rest = rms(&out[1600..]);
        assert!(first <= rest * 1.5, "the start is {:.1}x the room", first / rest);
        assert!(rest < 0.0002, "offset and hum left at {rest}");
    }

    #[test]
    fn the_mic_goes_on_when_the_computers_sound_stops_coming() {
        let mut ec = EchoCanceller::new();
        let mut got = 0;
        for _ in 0..30 {
            got += ec.process(&[0.01; 1600], &[]).len();
        }
        // Held back at most a second.
        assert!(got >= 30 * 1600 - S - FRAME, "{got}");
        got += ec.finish().len();
        assert_eq!(got, 30 * 1600);
    }
}
