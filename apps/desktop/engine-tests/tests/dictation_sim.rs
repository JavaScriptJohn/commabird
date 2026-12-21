//! End-to-end simulation of a dictation through the same rules the app uses:
//! a synthetic recording grows in real time, the chunker polls it every
//! 300 ms (as lib.rs does), pieces are "transcribed" by a fake speech-to-text
//! that knows which words each piece holds, and the result is stitched.
//!
//! The promise under test: every word spoken ends up in the transcript, once,
//! in order, whatever the voice level, the room noise, or the pauses.

use commabird_engine_tests::dsp::{self, Step};
use commabird_engine_tests::textflow;

// ---- a tiny deterministic random source -------------------------------------

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % 1_000_000) as f32 / 1_000_000.0
    }
    fn between(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.next()
    }
}

// ---- synthetic recordings -----------------------------------------------------

#[derive(Clone, Copy, Debug)]
struct Word {
    start: usize,
    end: usize,
}

struct Recording {
    samples: Vec<f32>,
    rate: u32,
    words: Vec<Word>,
}

#[derive(Clone, Copy, Debug)]
struct Voice {
    /// Peak level of a syllable (0.004 = a very quiet mic, 0.3 = loud).
    gain: f32,
    /// Background noise level.
    noise: f32,
    /// Silence before the first word, in seconds.
    lead_s: f32,
    /// Words per phrase (pause after each phrase).
    phrase: (usize, usize),
    /// Pause between phrases, in seconds.
    pause_s: (f32, f32),
    words: usize,
    seed: u64,
    rate: u32,
}

impl Default for Voice {
    fn default() -> Self {
        Voice { gain: 0.15, noise: 0.002, lead_s: 0.5, phrase: (3, 9), pause_s: (0.45, 1.2), words: 60, seed: 7, rate: 16_000 }
    }
}

fn speak(v: Voice) -> Recording {
    let rate = v.rate as usize;
    let mut rng = Rng(v.seed.max(1));
    let mut s: Vec<f32> = Vec::new();
    let mut words = Vec::new();
    let silence = |s: &mut Vec<f32>, rng: &mut Rng, secs: f32| {
        for _ in 0..(secs * rate as f32) as usize {
            s.push((rng.next() * 2.0 - 1.0) * v.noise);
        }
    };
    silence(&mut s, &mut rng, v.lead_s);
    let mut left_in_phrase = 0usize;
    for _ in 0..v.words {
        if left_in_phrase == 0 {
            if !words.is_empty() {
                let p = rng.between(v.pause_s.0, v.pause_s.1);
                silence(&mut s, &mut rng, p);
            }
            left_in_phrase = v.phrase.0 + (rng.next() * (v.phrase.1 - v.phrase.0 + 1) as f32) as usize;
        }
        left_in_phrase -= 1;
        // A word: 1-3 syllables of a buzzy voiced sound with a rise and fall.
        let syllables = 1 + (rng.next() * 3.0) as usize;
        let start = s.len();
        let pitch = rng.between(100.0, 220.0);
        for _ in 0..syllables {
            let len = (rng.between(0.12, 0.22) * rate as f32) as usize;
            let level = v.gain * rng.between(0.5, 1.0);
            for i in 0..len {
                let t = (s.len()) as f32 / rate as f32;
                let env = (std::f32::consts::PI * i as f32 / len as f32).sin().powi(2);
                let tone = (2.0 * std::f32::consts::PI * pitch * t).sin() * 0.6
                    + (4.0 * std::f32::consts::PI * pitch * t).sin() * 0.3
                    + (rng.next() * 2.0 - 1.0) * 0.1;
                s.push(tone * env * level + (rng.next() * 2.0 - 1.0) * v.noise);
            }
        }
        let end = s.len();
        words.push(Word { start, end });
        // The short dip between words inside a phrase.
        let gap = rng_gap(&mut rng);
        silence(&mut s, &mut rng, gap);
    }
    silence(&mut s, &mut rng, 0.6);
    Recording { samples: s, rate: v.rate, words }
}

fn rng_gap(rng: &mut Rng) -> f32 {
    rng.between(0.04, 0.14)
}

// ---- the chunker, polled like the app polls it --------------------------------

#[derive(Debug, Default)]
struct Run {
    /// (start, end) of each piece sent for transcription, in order.
    pieces: Vec<(usize, usize)>,
    skipped: Vec<(usize, usize)>,
    floor: f32,
}

/// Mirrors spawn_chunker + stitch in lib.rs: poll every 300 ms of recorded
/// audio, cut where `next_step` says, skip pieces without speech, and send
/// the tail when recording stops.
fn chunk(rec: &Recording, live: bool) -> Run {
    let (min_s, force_s) = if live { (3.5, 15.0) } else { (10.0, 40.0) };
    let rate = rec.rate;
    let step = (rate as f32 * 0.3) as usize;
    let mut run = Run::default();
    let mut cut = 0usize;
    let mut t = step;
    while t <= rec.samples.len() {
        let pending = &rec.samples[cut..t];
        run.floor = dsp::learn_floor(run.floor, pending, rate);
        if let Step::Cut { at, speech } = dsp::next_step(pending, rate, min_s, force_s, run.floor) {
            if speech {
                run.pieces.push((cut, cut + at));
            } else {
                run.skipped.push((cut, cut + at));
            }
            cut += at;
        }
        t += step;
    }
    let tail = &rec.samples[cut..];
    if !run.pieces.is_empty() {
        if dsp::tail_worth_sending(tail, rate, run.floor) {
            run.pieces.push((cut, rec.samples.len()));
        }
    } else {
        // No pieces: the app transcribes the whole recording in one go.
        run.pieces.push((0, rec.samples.len()));
    }
    run
}

/// A fake speech-to-text: a piece "hears" every word whose middle lies in it.
fn hear(rec: &Recording, piece: (usize, usize)) -> Vec<usize> {
    rec.words
        .iter()
        .enumerate()
        .filter(|(_, w)| {
            let mid = (w.start + w.end) / 2;
            mid >= piece.0 && mid < piece.1
        })
        .map(|(i, _)| i)
        .collect()
}

fn word_name(i: usize) -> String {
    format!("w{i}")
}

/// Transcribes each piece with the fake STT and stitches like the app.
fn transcript(rec: &Recording, run: &Run) -> (Vec<String>, String) {
    let parts: Vec<String> = run.pieces.iter().map(|p| hear(rec, *p).into_iter().map(word_name).collect::<Vec<_>>().join(" ")).collect();
    let joined = textflow::join_parts(&parts);
    (parts, joined)
}

fn expected(rec: &Recording) -> String {
    (0..rec.words.len()).map(word_name).collect::<Vec<_>>().join(" ")
}

/// Words that a cut went straight through (more than a sliver on each side).
fn split_words(rec: &Recording, run: &Run) -> Vec<usize> {
    let cuts: Vec<usize> = run.pieces.iter().chain(run.skipped.iter()).map(|p| p.1).collect();
    let margin = rec.rate as usize / 50; // 20 ms
    rec.words
        .iter()
        .enumerate()
        .filter(|(_, w)| cuts.iter().any(|c| *c > w.start + margin && *c + margin < w.end))
        .map(|(i, _)| i)
        .collect()
}

fn check(name: &str, v: Voice, live: bool) {
    let rec = speak(v);
    let run = chunk(&rec, live);
    let (_, got) = transcript(&rec, &run);
    let want = expected(&rec);
    assert_eq!(
        got, want,
        "{name}: words went missing or out of order\n  voice {v:?}\n  pieces {:?}\n  skipped {:?}\n  floor {}",
        run.pieces, run.skipped, run.floor
    );
    let split = split_words(&rec, &run);
    assert!(split.is_empty(), "{name}: cut through words {split:?}\n  voice {v:?}\n  pieces {:?}", run.pieces);
    // The safety net must not fire on a complete transcript...
    let floor = dsp::noise_floor(&rec.samples, rec.rate);
    let voiced = dsp::voiced_ms(&rec.samples, rec.rate, floor);
    let as_words = got.split_whitespace().map(|_| "word").collect::<Vec<_>>().join(" ");
    assert!(!textflow::looks_incomplete(&as_words, voiced), "{name}: safety net fired on a complete transcript ({voiced} ms voiced)");
}

// ---- the scenarios --------------------------------------------------------------

const LEVELS: [(&str, f32, f32); 6] = [
    ("very quiet mic, silent room", 0.004, 0.0002),
    ("quiet mic", 0.008, 0.0005),
    ("normal mic", 0.08, 0.002),
    ("loud mic", 0.4, 0.003),
    ("normal mic, noisy room", 0.08, 0.008),
    ("quiet mic, noisy room", 0.02, 0.004),
];

#[test]
fn every_word_arrives_live_typing() {
    for (name, gain, noise) in LEVELS {
        for seed in 1..=6 {
            check(name, Voice { gain, noise, seed, ..Default::default() }, true);
        }
    }
}

#[test]
fn every_word_arrives_normal_dictation() {
    for (name, gain, noise) in LEVELS {
        for seed in 1..=6 {
            check(name, Voice { gain, noise, seed, words: 90, ..Default::default() }, false);
        }
    }
}

#[test]
fn long_silence_before_speaking() {
    // Pressing the hotkey and thinking for a few seconds first: the first
    // piece is mostly silence with the first words at its end. This is the
    // case that used to lose the start of the dictation.
    for (name, gain, noise) in LEVELS {
        for lead in [1.5f32, 3.0, 5.0, 9.0] {
            for seed in 1..=3 {
                check(name, Voice { gain, noise, lead_s: lead, seed, ..Default::default() }, true);
                check(name, Voice { gain, noise, lead_s: lead, seed, ..Default::default() }, false);
            }
        }
    }
}

#[test]
fn long_thinking_pauses() {
    for (name, gain, noise) in LEVELS {
        for seed in 1..=3 {
            let v = Voice { gain, noise, seed, pause_s: (2.0, 6.0), phrase: (2, 5), ..Default::default() };
            check(name, v, true);
            check(name, v, false);
        }
    }
}

#[test]
fn quick_talker_with_short_pauses() {
    for (name, gain, noise) in LEVELS {
        for seed in 1..=3 {
            let v = Voice { gain, noise, seed, pause_s: (0.42, 0.6), phrase: (6, 14), words: 120, ..Default::default() };
            check(name, v, true);
            check(name, v, false);
        }
    }
}

#[test]
fn a_few_words_only() {
    for (name, gain, noise) in LEVELS {
        for words in [1usize, 2, 4, 7] {
            check(name, Voice { gain, noise, words, seed: words as u64, ..Default::default() }, true);
        }
    }
}

#[test]
fn works_at_48k() {
    for (name, gain, noise) in LEVELS {
        check(name, Voice { gain, noise, rate: 48_000, words: 40, seed: 3, ..Default::default() }, true);
    }
}

#[test]
fn a_silent_stretch_is_skipped_but_nothing_else() {
    // Two bursts of talking with ten seconds of silence between them: the
    // silent stretch may be skipped, every word must still arrive.
    let rate = 16_000u32;
    let a = speak(Voice { words: 12, seed: 4, lead_s: 0.3, ..Default::default() });
    let b = speak(Voice { words: 12, seed: 5, lead_s: 10.0, ..Default::default() });
    let offset = a.samples.len();
    let mut samples = a.samples.clone();
    samples.extend_from_slice(&b.samples);
    let mut words = a.words.clone();
    words.extend(b.words.iter().map(|w| Word { start: w.start + offset, end: w.end + offset }));
    let rec = Recording { samples, rate, words };
    let run = chunk(&rec, true);
    let (_, got) = transcript(&rec, &run);
    assert_eq!(got, expected(&rec), "pieces {:?} skipped {:?}", run.pieces, run.skipped);
}

// ---- live typing end to end -------------------------------------------------------

/// A text box: what's on screen, with the cursor at the end.
struct Screen(String);
impl Screen {
    fn typed(&mut self, s: &str) {
        self.0.push_str(s);
    }
    fn backspace(&mut self, n: usize) {
        for _ in 0..n {
            self.0.pop();
        }
    }
}

/// Plays the end of a live-typed dictation the way lib.rs does: maybe erase
/// (only when the text before the cursor matches), then type.
fn finish_live(screen: &mut Screen, typed: &str, final_text: &str, untyped: &str, cursor_text_matches: bool) {
    let r = textflow::live_replacement(typed, final_text, untyped, true, true);
    if r.erase > 0 {
        let safe = cursor_text_matches && screen.0.ends_with(typed);
        if safe {
            screen.backspace(r.erase);
            screen.typed(&r.text);
        } else {
            screen.typed(&r.fallback);
        }
    } else {
        screen.typed(&r.text);
    }
}

#[test]
fn live_typing_never_touches_earlier_text() {
    for (name, gain, noise) in LEVELS {
        for seed in 1..=4 {
            let rec = speak(Voice { gain, noise, seed, words: 50, ..Default::default() });
            let run = chunk(&rec, true);
            let (parts, raw) = transcript(&rec, &run);
            // Live typing typed all but the last piece (it arrives after stop).
            let typed_pieces = parts.len().saturating_sub(1);
            let mut joiner = textflow::Joiner::default();
            let typed: String = parts.iter().take(typed_pieces).filter_map(|p| joiner.push(p)).collect();
            let untyped = textflow::untyped_after(&parts, typed_pieces);
            let polished = format!("{}. ", raw.to_uppercase());
            let earlier = "Dear team, here is my update: ";

            // The app can see the text: the live words are swapped for the polished ones.
            let mut screen = Screen(format!("{earlier}{typed}"));
            finish_live(&mut screen, &typed, &polished, &untyped, true);
            assert!(screen.0.starts_with(earlier), "{name}: earlier text damaged: {:?}", screen.0);
            if !typed.is_empty() {
                assert_eq!(screen.0, format!("{earlier}{polished}"), "{name}");
            }

            // The app hides its text, or the user clicked elsewhere: nothing is
            // erased and every word still lands.
            let mut screen = Screen(format!("{earlier}{typed}"));
            finish_live(&mut screen, &typed, &polished, &untyped, false);
            assert!(screen.0.starts_with(earlier), "{name}: earlier text damaged: {:?}", screen.0);
            let words_on_screen = textflow::normalize(&screen.0[earlier.len()..]);
            assert_eq!(words_on_screen, textflow::normalize(&raw), "{name}: words lost when the swap was skipped");
        }
    }
}

// ---- holding the hotkey and saying nothing ---------------------------------------

/// Room noise only, optionally with a drifting level (a fan, traffic) and a
/// key click or two.
fn hold_silent(secs: f32, noise: f32, drift: f32, clicks: usize, seed: u64) -> Vec<f32> {
    let rate = 16_000usize;
    let mut rng = Rng(seed);
    let n = (secs * rate as f32) as usize;
    let mut s: Vec<f32> = (0..n)
        .map(|i| {
            let wobble = 1.0 + drift * (2.0 * std::f32::consts::PI * 0.3 * i as f32 / rate as f32).sin();
            (rng.next() * 2.0 - 1.0) * noise * wobble
        })
        .collect();
    for c in 0..clicks {
        let at = (n / (clicks + 1)) * (c + 1);
        for (k, v) in s[at..(at + 400).min(n)].iter_mut().enumerate() {
            *v += 0.3 * (-(k as f32) / 60.0).exp() * if k % 2 == 0 { 1.0 } else { -1.0 };
        }
    }
    s
}

#[test]
fn holding_the_hotkey_in_silence_sends_nothing() {
    for (name, _, noise) in LEVELS {
        for secs in [0.6f32, 1.5, 4.0, 12.0] {
            for (drift, clicks) in [(0.0, 0), (0.2, 0), (0.0, 1), (0.2, 1)] {
                let s = hold_silent(secs, noise, drift, clicks, 5);
                let floor = dsp::noise_floor(&s, 16_000);
                let voiced = dsp::voiced_ms(&s, 16_000, floor);
                if clicks == 0 {
                    assert!(voiced < dsp::MIN_TALK_MS, "{name}: {secs} s of silence (drift {drift}) looked like {voiced} ms of talking");
                } else {
                    // A click gets through the gate, but with so little talking
                    // a dictionary read-back is still dropped.
                    let terms = vec!["Tauri".to_string(), "Groq".to_string()];
                    assert!(voiced <= 100, "{name}: {secs} s of silence with a click looked like {voiced} ms of talking");
                    assert!(textflow::is_prompt_echo("Tauri.", &terms, Some(voiced)));
                }
            }
        }
    }
}

#[test]
fn even_one_quick_word_is_sent() {
    for (name, gain, noise) in LEVELS {
        for lead_s in [0.05f32, 0.3] {
            for seed in 1..=8 {
                let rec = speak(Voice { gain, noise, lead_s, words: 1, seed, ..Default::default() });
                let floor = dsp::noise_floor(&rec.samples, rec.rate);
                let voiced = dsp::voiced_ms(&rec.samples, rec.rate, floor);
                assert!(voiced >= dsp::MIN_TALK_MS, "{name}: one word (lead {lead_s} s, seed {seed}) heard as only {voiced} ms");
                // Clear of the room's noise, it is also heard as a voice (and so
                // sent with the spelling hints).
                let clear = gain >= noise * 10.0;
                assert!(!clear || dsp::heard_talking(&rec.samples, rec.rate, floor), "{name}: one word (lead {lead_s} s, seed {seed}) not heard as a voice");
            }
        }
    }
}
