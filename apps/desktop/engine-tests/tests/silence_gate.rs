//! Holding the hotkey and saying nothing must not be mistaken for a voice,
//! whatever the room does meanwhile (audio without a voice goes to the speech
//! model without the spelling hints it would read back); any real word must
//! still get through.

use commabird_engine_tests::{dsp, echo, hearing::{self, Ears, Verdict}};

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

const RATE: u32 = 16_000;

#[test]
fn a_sustained_unvoiced_burst_does_not_override_the_detector() {
    // Generate a repeatable unvoiced burst in memory. No audio fixture.
    let mut samples = room("white", 3.0, 0.00003, 42);
    let burst = room("white", 1.0, 0.035, 73);
    samples[RATE as usize..2 * RATE as usize].copy_from_slice(&burst);
    let samples = dsp::wav_samples(&dsp::to_wav(&samples, RATE));
    let cleaned = echo::MicCleaner::new(RATE).push(&samples, &[]);
    for pcm in [&samples, &cleaned] {
        let floor = dsp::noise_floor(pcm, RATE);
        let loud_ms = dsp::voiced_ms(pcm, RATE, floor);
        let pitch = dsp::heard_talking(pcm, RATE, floor);
        let ears = Ears { loud_ms, pitch, detector_ms: Some(0) };
        assert_eq!(hearing::judge(ears), Verdict::Doubt);
        let normalized = dsp::wav_samples(&dsp::to_wav(pcm, RATE));
        assert_eq!(hearing::judge_recording(ears, &normalized), Verdict::Quiet);
    }
}

#[test]
fn a_faint_pitch_under_a_louder_ring_cannot_overrule_silero() {
    let mut pcm = room("white", 3.0, 0.00003, 42);
    let start = RATE as usize / 2;
    let end = start + RATE as usize * 2;
    for (i, x) in pcm[start..end].iter_mut().enumerate() {
        *x += 0.003 * (std::f32::consts::TAU * 180.0 * i as f32 / RATE as f32).sin();
    }
    assert!(dsp::sustained_pitch(&pcm, 2000));
    // A stronger 4 kHz ring disappears when downsampled for the pitch
    // check. The residual 180 Hz tone alone would pass that check.
    for (i, x) in pcm[start..end].iter_mut().enumerate() {
        *x += [0.0, 0.02, 0.0, -0.02][i % 4];
    }
    let floor = dsp::noise_floor(&pcm, RATE);
    assert!(dsp::talk_ms(&pcm, RATE, floor, 250) >= 250);
    assert!(!dsp::sustained_pitch(&pcm, 2000));
}

#[test]
fn a_missed_voice_still_gets_a_bare_request() {
    let mut pcm = room("white", 4.0, 0.00003, 42);
    for i in 0..5 {
        add_word(&mut pcm, 0.2 + i as f32 * 0.7, 0.4, 0.006, 160.0 + i as f32 * 12.0, i);
    }
    let floor = dsp::noise_floor(&pcm, RATE);
    let loud_ms = dsp::voiced_ms(&pcm, RATE, floor);
    let ears = Ears { loud_ms, pitch: dsp::heard_talking(&pcm, RATE, floor), detector_ms: Some(0) };
    let normalized = dsp::wav_samples(&dsp::to_wav(&pcm, RATE));
    assert_eq!(hearing::judge_recording(ears, &normalized), Verdict::Doubt);
    assert_eq!(ears.in_passing(), Verdict::Quiet);
    // The extra check does not run when Silero finds a whisper or is absent.
    let whisper = Ears { detector_ms: Some(1400), pitch: false, ..ears };
    assert_eq!(hearing::judge_recording(whisper, &[]), Verdict::Talk);
    assert_eq!(hearing::judge_recording(Ears { detector_ms: None, ..whisper }, &[]), Verdict::Unsure);
}

#[test]
fn a_word_can_fill_every_complete_window_of_a_short_recording() {
    for rate in [16_000, 48_000] {
        let hz = rate as usize;
        let mut pcm: Vec<f32> = (0..hz * 38 / 100).map(|i| {
            let level = if i < hz / 50 || i >= hz * 36 / 100 { 0.001 } else { 0.08 };
            level * (std::f32::consts::TAU * 185.0 * i as f32 / rate as f32).sin()
        }).collect();
        // A quantized tail can be digital zero. The other edge still
        // carries a usable estimate. A constant hum has no quiet edge.
        for silent_tail in [false, true] {
            if silent_tail { pcm[hz * 36 / 100..].fill(0.0); }
            let floor = dsp::noise_floor(&pcm, rate);
            assert!(dsp::voiced_ms(&pcm, rate, floor) >= hearing::WORD_LOUD_MS);
            assert!(dsp::heard_talking(&pcm, rate, floor));
        }
        let hum = &pcm[hz / 50..hz * 35 / 100];
        assert_eq!(dsp::voiced_ms(hum, rate, dsp::noise_floor(hum, rate)), 0);
    }
}

#[test]
fn repeated_decaying_taps_cannot_override_a_silent_detector() {
    let mut pcm = vec![0.0; 3 * RATE as usize];
    for i in 0..9 {
        let start = 1024 + i * 5100;
        for (j, sample) in pcm[start..].iter_mut().take(4000).enumerate() {
            let t = j as f32;
            *sample = 0.15 * (-t / 80.0).exp() * (std::f32::consts::TAU * 135.0 * t / RATE as f32).sin();
        }
    }
    let mut cleaner = echo::MicCleaner::new(RATE);
    let mut filtered = Vec::new();
    for chunk in pcm.chunks(480) { filtered.extend(cleaner.push(chunk, &[])); }
    filtered.extend(cleaner.finish());
    let ears = Ears { loud_ms: 1400, pitch: true, detector_ms: Some(0) };
    let normalized = dsp::wav_samples(&dsp::to_wav(&filtered, RATE));
    assert_eq!(hearing::judge_recording(ears, &normalized), Verdict::Quiet);
    // A genuine detector hit does not use the override at all.
    assert_eq!(hearing::judge_recording(Ears { detector_ms: Some(900), ..ears }, &normalized), Verdict::Talk);
}

#[test]
fn one_loud_transient_does_not_disqualify_quieter_speech_later() {
    let mut pcm = room("white", 4.0, 0.00003, 42);
    pcm[100..260].fill(0.85);
    for i in 0..4 {
        add_word(&mut pcm, 1.0 + i as f32 * 0.6, 0.4, 0.02, 165.0, i);
    }
    assert!(dsp::sustained_pitch(&pcm, 1500));
}

/// Kinds of room sound with nobody talking.
fn room(kind: &str, secs: f32, level: f32, seed: u64) -> Vec<f32> {
    let n = (secs * RATE as f32) as usize;
    let mut rng = Rng(seed);
    let (mut b, mut p) = (0f32, [0f32; 3]);
    (0..n)
        .map(|i| {
            let t = i as f32 / RATE as f32;
            let w = rng.white();
            match kind {
                "white" => w * level,
                // Fan rumble: strongly low-passed noise.
                "brown" => {
                    b = (b * 0.995 + w * 0.05).clamp(-1.0, 1.0);
                    b * level * 4.0
                }
                "pink" => {
                    p[0] = 0.997 * p[0] + 0.03 * w;
                    p[1] = 0.985 * p[1] + 0.03 * w;
                    p[2] = 0.95 * p[2] + 0.06 * w;
                    (p[0] + p[1] + p[2] + 0.1 * w) * level * 3.0
                }
                // A webcam mic's automatic gain turning the hiss up 12x as the quiet goes on.
                "agc" => w * level * (1.0 + 11.0 * (t / secs.max(0.1)).min(1.0)),
                // Breathing: slow swells of hiss.
                "breath" => w * level * (1.0 + 8.0 * (std::f32::consts::PI * t / 1.6).sin().powi(8)),
                // Mains hum under the hiss.
                "hum" => w * level + 0.8 * level * (2.0 * std::f32::consts::PI * 120.0 * t).sin(),
                _ => unreachable!(),
            }
        })
        .collect()
}

fn add_clicks(s: &mut [f32], count: usize, seed: u64) {
    let mut rng = Rng(seed);
    let n = s.len();
    for c in 0..count {
        let at = (n / (count + 1)) * (c + 1);
        let amp = 0.05 + 0.3 * rng.next();
        for (k, v) in s[at..(at + 500).min(n)].iter_mut().enumerate() {
            *v += amp * (-(k as f32) / 70.0).exp() * rng.white();
        }
    }
}

fn add_word(s: &mut [f32], at_s: f32, len_s: f32, gain: f32, pitch: f32, seed: u64) {
    let mut rng = Rng(seed);
    let from = (at_s * RATE as f32) as usize;
    let len = (len_s * RATE as f32) as usize;
    for i in 0..len.min(s.len() - from) {
        let t = (from + i) as f32 / RATE as f32;
        let env = (std::f32::consts::PI * i as f32 / len as f32).sin().powi(2);
        let tone = (2.0 * std::f32::consts::PI * pitch * t).sin() * 0.6
            + (4.0 * std::f32::consts::PI * pitch * t).sin() * 0.3
            + (6.0 * std::f32::consts::PI * pitch * t).sin() * 0.15
            + rng.white() * 0.15;
        s[from + i] += tone * env * gain;
    }
}

const KINDS: [&str; 6] = ["white", "brown", "pink", "agc", "breath", "hum"];
const ROOMS: [f32; 4] = [0.00003, 0.0004, 0.002, 0.008];

#[test]
fn silence_of_every_kind_is_not_sent() {
    for kind in KINDS {
        for level in ROOMS {
            for secs in [0.8f32, 2.0, 6.0] {
                for clicks in [0usize, 1, 3] {
                    for seed in 1..=3u64 {
                        let mut s = room(kind, secs, level, seed * 31 + clicks as u64);
                        add_clicks(&mut s, clicks, seed);
                        let floor = dsp::noise_floor(&s, RATE);
                        let talk = dsp::talk_ms(&s, RATE, floor, 10_000);
                        assert!(
                            !dsp::heard_talking(&s, RATE, floor),
                            "{kind} room at {level}, {secs} s, {clicks} clicks, seed {seed}: heard talking ({talk} ms pitched, {} ms loud)",
                            dsp::voiced_ms(&s, RATE, floor)
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn one_short_word_is_heard_in_every_room() {
    for kind in KINDS {
        for level in ROOMS {
            for (len, pitch) in [(0.18f32, 95.0f32), (0.25, 140.0), (0.3, 230.0), (0.22, 320.0)] {
                for seed in 1..=3u64 {
                    for mult in [3.0f32, 10.0] {
                        let mut s = room(kind, 1.5, level, seed);
                        add_clicks(&mut s, 1, seed);
                        let gain = (level * mult).max(0.004);
                        add_word(&mut s, 0.6, len, gain, pitch, seed);
                        let floor = dsp::noise_floor(&s, RATE);
                        // Never dropped: anything above the room's noise is sent.
                        assert!(dsp::voiced_ms(&s, RATE, floor) >= dsp::MIN_TALK_MS, "{kind} room at {level}: a word x{mult} was dropped");
                        // A clear word is also recognised as a voice, so it is
                        // sent with the spelling hints. A word buried in the
                        // room's noise may go without them.
                        if mult >= 10.0 && !matches!(kind, "agc" | "breath") {
                            assert!(
                                dsp::heard_talking(&s, RATE, floor),
                                "{kind} room at {level}: a {len} s word at {pitch} Hz (gain {gain}) was not heard as a voice"
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn works_at_48k() {
    let up = |s: &[f32]| s.iter().flat_map(|v| [*v, *v, *v]).collect::<Vec<f32>>();
    let mut quiet = room("agc", 3.0, 0.0004, 9);
    add_clicks(&mut quiet, 2, 9);
    let q = up(&quiet);
    assert!(!dsp::heard_talking(&q, 48_000, dsp::noise_floor(&q, 48_000)));
    add_word(&mut quiet, 1.0, 0.25, 0.01, 150.0, 9);
    let w = up(&quiet);
    assert!(dsp::heard_talking(&w, 48_000, dsp::noise_floor(&w, 48_000)));
}
