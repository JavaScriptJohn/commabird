//! Times the audio work a dictation or a call does on this machine:
//!
//! ```
//! cargo run --release --example perf
//! ```
//!
//! The app itself is built with its own release profile (see
//! src-tauri/Cargo.toml); to time with exactly those settings, pass the same
//! profile here, for example
//! `CARGO_PROFILE_RELEASE_OPT_LEVEL=s CARGO_PROFILE_RELEASE_LTO=true CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1`.

use commabird_engine_tests::{callaudio, dsp, echo};
use std::hint::black_box;
use std::time::Instant;

const S: usize = 16_000;

/// Noise shaped like talking, with a pitch: syllables about four times a
/// second over a 140 Hz buzz.
fn talk(len: usize, rate: usize, seed: &mut u32) -> Vec<f32> {
    (0..len)
        .map(|i| {
            *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = (*seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0;
            let t = i as f32 / rate as f32;
            let buzz = (t * 140.0 * std::f32::consts::TAU).sin();
            (0.6 * buzz + 0.4 * noise) * (0.55 + 0.45 * (t * 4.0 * std::f32::consts::TAU).sin()) * 0.1
        })
        .collect()
}

fn hiss(len: usize, seed: &mut u32) -> Vec<f32> {
    (0..len)
        .map(|_| {
            *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((*seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0) * 0.0005
        })
        .collect()
}

/// Runs `f` `n` times and prints the best time, against `audio_s` seconds
/// of audio (how many times faster than real time).
fn time(name: &str, audio_s: f32, n: usize, mut f: impl FnMut()) -> f64 {
    let mut best = f64::MAX;
    for _ in 0..n {
        let t = Instant::now();
        f();
        best = best.min(t.elapsed().as_secs_f64());
    }
    let x = if audio_s > 0.0 { format!("  ({:.0}x real time, {:.2}% of a core)", audio_s as f64 / best, best / audio_s as f64 * 100.0) } else { String::new() };
    println!("{name:<58} {:>9.3} ms{x}", best * 1000.0);
    best
}

fn main() {
    let secs = 60usize;
    let mut seed = 7u32;
    let mic48 = talk(secs * 48_000, 48_000, &mut seed);
    let speech16 = talk(secs * S, S, &mut seed);
    let quiet16 = hiss(secs * S, &mut seed);
    let far16 = talk(secs * S, S, &mut seed);
    let step48 = 48_000 * 30 / 1000;
    let step16 = S * 30 / 1000;

    println!("{secs} s of audio, best of a few runs\n");

    time("mic cleaner: 48 kHz mic, no computer sound (30 ms pushes)", secs as f32, 3, || {
        let mut mc = echo::MicCleaner::new(48_000);
        let mut n = 0;
        for c in mic48.chunks(step48) {
            n += mc.push(c, &[]).len();
        }
        black_box(n);
    });
    time("mic cleaner: 48 kHz mic + computer sound (AEC3)", secs as f32, 3, || {
        let mut mc = echo::MicCleaner::new(48_000);
        mc.hear_computer();
        let mut n = 0;
        for (c, f) in mic48.chunks(step48).zip(far16.chunks(step16)) {
            n += mc.push(c, f).len();
        }
        n += mc.finish().len();
        black_box(n);
    });
    time("call echo canceller (AEC3 + high-pass), 16 kHz", secs as f32, 3, || {
        let mut ec = echo::EchoCanceller::new();
        let mut n = 0;
        for (c, f) in speech16.chunks(step16).zip(far16.chunks(step16)) {
            n += ec.process(c, f).len();
        }
        n += ec.finish().len();
        black_box(n);
    });
    time("resampler 48 -> 16 kHz (30 ms pushes)", secs as f32, 5, || {
        let mut r = callaudio::Resampler::new(48_000, 16_000);
        let mut n = 0;
        for c in mic48.chunks(step48) {
            n += r.push(c).len();
        }
        black_box(n);
    });

    println!();
    let floor = dsp::noise_floor(&quiet16, S as u32);
    time("noise_floor (16 kHz)", secs as f32, 10, || {
        black_box(dsp::noise_floor(black_box(&speech16), S as u32));
    });
    time("voiced_ms (16 kHz)", secs as f32, 10, || {
        black_box(dsp::voiced_ms(black_box(&speech16), S as u32, floor));
    });
    time("heard_talking on speech (stops at the first vowel)", secs as f32, 10, || {
        black_box(dsp::heard_talking(black_box(&speech16), S as u32, floor));
    });
    time("talk_ms on speech, whole recording (pitch tracker)", secs as f32, 3, || {
        black_box(dsp::talk_ms(black_box(&speech16), S as u32, floor, u32::MAX));
    });
    // A loud hum with no voice: every frame is loud, none has a pitch, so
    // the pitch tracker runs to the end.
    let hum: Vec<f32> = quiet16.iter().map(|v| v * 40.0).collect();
    time("heard_talking on loud hiss (no voice: scans it all)", secs as f32, 3, || {
        black_box(dsp::heard_talking(black_box(&hum), S as u32, floor));
    });
    time("to_wav (16 kHz)", secs as f32, 10, || {
        black_box(dsp::to_wav(black_box(&speech16), S as u32));
    });
    let wav = dsp::to_wav(&speech16, S as u32);
    time("wav_samples (16 kHz)", secs as f32, 10, || {
        black_box(dsp::wav_samples(black_box(&wav)));
    });

    println!();
    // The live chunker every 300 ms, with 15 s waiting since the last cut.
    let pending = &speech16[..15 * S];
    time("chunker tick: learn_floor + next_step on 15 s pending", 0.0, 20, || {
        let f = dsp::learn_floor(0.0, black_box(pending), S as u32);
        black_box(dsp::next_step(pending, S as u32, 3.5, 15.0, f));
    });
    let long = &speech16[..40 * S];
    time("chunker tick: learn_floor + next_step on 40 s pending", 0.0, 20, || {
        let f = dsp::learn_floor(0.0, black_box(long), S as u32);
        black_box(dsp::next_step(long, S as u32, 10.0, 40.0, f));
    });
}
