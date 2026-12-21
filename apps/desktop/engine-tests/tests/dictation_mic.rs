//! The mic as dictation records it (echo::MicCleaner: 16 kHz, high-passed,
//! the computer's sound taken out once it's heard) must sound like the same
//! room from the first moment to the last.
//!
//! CommaBird 0.17.0 high-passed the mic only from when the computer's sound
//! started coming, a moment into the recording. A mic that rests off zero or
//! hums (a webcam mic) was louder for that first moment than for the
//! rest, the silence checks took it for talking, and a silent hold went to
//! the speech model with the spelling hints, which it read back.

use commabird_engine_tests::{dsp, echo::MicCleaner};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % 1_000_000) as f32 / 1_000_000.0
    }
    fn white(&mut self) -> f32 {
        self.next() * 2.0 - 1.0
    }
}

const MIC_RATE: u32 = 48_000;
const RATE: u32 = 16_000;

/// A quiet room on a 48 kHz mic that rests at `offset`, nobody talking.
fn room(kind: &str, secs: f32, level: f32, offset: f32, seed: u64) -> Vec<f32> {
    let n = (secs * MIC_RATE as f32) as usize;
    let mut rng = Rng(seed);
    let mut b = 0f32;
    (0..n)
        .map(|i| {
            let t = i as f32 / MIC_RATE as f32;
            let w = rng.white();
            offset
                + match kind {
                    "hiss" => w * level,
                    // Fan rumble.
                    "rumble" => {
                        b = (b * 0.9983 + w * 0.0167).clamp(-1.0, 1.0);
                        b * level * 4.0
                    }
                    // Mains hum, louder than the hiss under it.
                    "hum" => w * level + 3.0 * level * (std::f32::consts::TAU * 60.0 * t).sin(),
                    _ => unreachable!(),
                }
        })
        .collect()
}

/// A word: a voiced tone with harmonics under a sine envelope.
fn add_word(s: &mut [f32], at_s: f32, len_s: f32, gain: f32, pitch: f32, seed: u64) {
    let mut rng = Rng(seed);
    let from = (at_s * MIC_RATE as f32) as usize;
    let len = (len_s * MIC_RATE as f32) as usize;
    for i in 0..len.min(s.len() - from) {
        let t = (from + i) as f32 / MIC_RATE as f32;
        let env = (std::f32::consts::PI * i as f32 / len as f32).sin().powi(2);
        let tone = (std::f32::consts::TAU * pitch * t).sin() * 0.6
            + (2.0 * std::f32::consts::TAU * pitch * t).sin() * 0.3
            + (3.0 * std::f32::consts::TAU * pitch * t).sin() * 0.15
            + rng.white() * 0.15;
        s[from + i] += tone * env * gain;
    }
}

/// Records `mic` the way lib.rs does: 30 ms at a time, the computer's sound
/// (silence here, nothing playing) heard from `heard_from_ms`, or never.
fn record(mic: &[f32], heard_from_ms: Option<usize>) -> Vec<f32> {
    let mut mc = MicCleaner::new(MIC_RATE);
    let step = MIC_RATE as usize * 30 / 1000;
    let mut out = Vec::new();
    let mut heard = false;
    for (k, chunk) in mic.chunks(step).enumerate() {
        if !heard && heard_from_ms.is_some_and(|ms| k * 30 >= ms) {
            mc.hear_computer();
            heard = true;
        }
        let far = if heard { vec![0.0; chunk.len() / 3] } else { Vec::new() };
        out.extend(mc.push(chunk, &far));
    }
    out.extend(mc.finish());
    out
}

const KINDS: [&str; 3] = ["hiss", "rumble", "hum"];
const LEVELS: [f32; 3] = [0.00003, 0.0004, 0.002];
const OFFSETS: [f32; 3] = [0.0, 0.001, 0.005];
/// When the computer's sound starts coming: at once, a moment in (Windows
/// opens each output first), or never (mute while dictating, a call).
const HEARD: [Option<usize>; 5] = [None, Some(0), Some(150), Some(400), Some(800)];

#[test]
fn a_silent_hold_sounds_like_its_room_throughout() {
    for kind in KINDS {
        for level in LEVELS {
            for offset in OFFSETS {
                for heard in HEARD {
                    let out = record(&room(kind, 3.0, level, offset, 7), heard);
                    let at = |from: f32, to: f32| dsp::rms(&out[(from * RATE as f32) as usize..(to * RATE as f32) as usize]);
                    let (start, rest) = (at(0.0, 0.8), at(1.0, 3.0));
                    let case = format!("{kind} at {level}, resting at {offset}, computer heard from {heard:?} ms");
                    assert!(start <= rest * 1.25 && rest <= start * 1.25, "{case}: first 0.8 s at {start:.6}, the rest at {rest:.6}");
                    let floor = dsp::noise_floor(&out, RATE);
                    assert!(!dsp::heard_talking(&out, RATE, floor), "{case}: heard talking");
                    if kind != "rumble" {
                        // A steady room isn't sent at all.
                        let voiced = dsp::voiced_ms(&out, RATE, floor);
                        assert!(voiced < dsp::MIN_TALK_MS, "{case}: {voiced} ms above the room's noise");
                    }
                }
            }
        }
    }
}

#[test]
fn a_word_is_still_heard_in_every_room() {
    for kind in KINDS {
        for level in LEVELS {
            for offset in OFFSETS {
                for heard in HEARD {
                    for (at_s, len, pitch) in [(0.05f32, 0.25f32, 110.0f32), (0.6, 0.18, 95.0), (1.2, 0.3, 230.0)] {
                        let mut mic = room(kind, 2.0, level, offset, 11);
                        add_word(&mut mic, at_s, len, (level * 10.0).max(0.004), pitch, 11);
                        let out = record(&mic, heard);
                        let floor = dsp::noise_floor(&out, RATE);
                        let case = format!("{kind} at {level}, resting at {offset}, heard from {heard:?} ms: a {len} s word at {at_s} s, {pitch} Hz");
                        assert!(dsp::voiced_ms(&out, RATE, floor) >= dsp::MIN_TALK_MS, "{case}: dropped");
                        assert!(dsp::heard_talking(&out, RATE, floor), "{case}: not heard as a voice");
                    }
                }
            }
        }
    }
}
