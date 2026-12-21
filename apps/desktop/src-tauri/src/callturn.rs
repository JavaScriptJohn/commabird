//! One turn of a recorded call on its way to the speech model and back:
//! whether it goes with the word list, and what of the model's answer is
//! kept. The same guards a dictation has (see textflow.rs), tuned for calls:
//! a turn the voice detector cut out of a call can be a cough, a keyboard,
//! a chair or the room's hum, and a model given the word list reads it back
//! on such sound ("Luvee"), or makes up a line ("00:00", a line in Spanish).
//!
//! Platform-free: engine-tests runs it.

use crate::calllines::Side;
use crate::{dsp, textflow};

const RATE: u32 = 16_000;

/// How a turn is sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    /// Whether the word list goes with it: only when a voice can be heard.
    pub hints: bool,
    /// How much of it sounds like a voice (steady pitch), in milliseconds.
    pub voiced_ms: u32,
}

/// Each side's background level as the call goes on: the quietest level
/// heard so far in each new stretch of audio (see dsp::learn_floor).
#[derive(Clone, Copy, Debug, Default)]
pub struct Floors {
    me: f32,
    them: f32,
}

impl Floors {
    /// Learns from a side's newest audio (a second or more of it).
    pub fn learn(&mut self, side: Side, pcm: &[f32]) {
        let f = match side {
            Side::Me => &mut self.me,
            Side::Them => &mut self.them,
        };
        *f = dsp::learn_floor(*f, pcm, RATE);
    }

    pub fn get(&self, side: Side) -> f32 {
        match side {
            Side::Me => self.me,
            Side::Them => self.them,
        }
    }

    /// Both tracks of a whole call, learned in 10 s steps as if recorded.
    pub fn of(me: &[f32], them: &[f32]) -> Self {
        let mut f = Floors::default();
        for c in me.chunks(10 * RATE as usize) {
            f.learn(Side::Me, c);
        }
        for c in them.chunks(10 * RATE as usize) {
            f.learn(Side::Them, c);
        }
        f
    }
}

/// How a turn of `pcm` (16 kHz) goes out, against its side's `floor`.
pub fn plan(pcm: &[f32], floor: f32) -> Plan {
    let floor = dsp::room_floor(dsp::noise_floor(pcm, RATE), floor);
    Plan { hints: dsp::heard_talking(pcm, RATE, floor), voiced_ms: dsp::talk_ms(pcm, RATE, floor, 3_000) }
}

/// What of a speech model's answer for a turn is kept ("" for nothing):
/// lines in another alphabet than the call so far (`said`), the word list
/// read back, made-up filler and clock times, as in a dictation. A short
/// "Thank you." or "Bye." said with a voice stays: on a call people say
/// them, while Whisper writes them on silence.
pub fn keep(text: &str, plan: &Plan, hints: &[String], language: &str, said: Option<&str>) -> String {
    let said = said.filter(|s| !s.trim().is_empty());
    let text = textflow::drop_stray_script(text, language, said);
    let t = text.trim();
    if t.is_empty() || made_up_numbers(t) {
        return String::new();
    }
    if plan.voiced_ms >= SPOKEN_MS && textflow::is_hallucination(t) {
        return t.to_string();
    }
    textflow::strip_echo(t, hints, None, Some(plan.voiced_ms))
}

/// A voice this long makes a short line a real one.
const SPOKEN_MS: u32 = 250;

/// A line with no word in it, only clock times or zeros ("00", "00:00",
/// "0:00 - 0:05"): what a model writes for a turn with nothing it could
/// understand. A number on its own that someone said ("15.") has letters
/// around it or isn't all zeros, so it stays.
fn made_up_numbers(t: &str) -> bool {
    if t.chars().any(char::is_alphabetic) {
        return false;
    }
    let digits: String = t.chars().filter(char::is_ascii_digit).collect();
    digits.is_empty() || digits.chars().all(|c| c == '0') || t.contains(':')
}

/// How far (dB) below a side's speech a short line's loudest moment may be
/// and still be that person talking. On the sample calls the made-up "Yeah."s
/// (room noise, a game's sound reaching the mic) were 28 to 41 dB below normal
/// speech, quiet real ones 21 to 22 dB below.
pub const QUIET_DB: f32 = 24.0;
/// Lines of up to this many words are checked: a made-up line is a word or two.
const SHORT_WORDS: usize = 3;
/// The speech level needs this much talking (in lines longer than that) to go by.
const LEVEL_MS: usize = 2_000;
const FRAME: usize = RATE as usize / 50;

/// The loudness (dB) of each 20 ms of 16 kHz samples.
pub fn frame_db(pcm: &[f32]) -> Vec<f32> {
    pcm.chunks_exact(FRAME)
        .map(|f| {
            let ms = f.iter().map(|x| x * x).sum::<f32>() / FRAME as f32;
            10.0 * (ms + 1e-18).log10()
        })
        .collect()
}

/// Whether a line is short enough to be checked by [`too_quiet`].
pub fn is_short(text: &str) -> bool {
    text.split_whitespace().count() <= SHORT_WORDS
}

/// A side's speech level: the 90th percentile of the 20 ms levels inside its
/// longer lines (`frames`, from [`frame_db`]). `None` with under 2 s of them.
pub fn speech_level(mut frames: Vec<f32>) -> Option<f32> {
    if frames.len() * 20 < LEVEL_MS {
        return None;
    }
    frames.sort_by(|a, b| a.total_cmp(b));
    Some(frames[(frames.len() * 9 / 10).min(frames.len() - 1)])
}

/// Whether a short line's audio is too quiet to be the person talking: its
/// loudest 20 ms is more than [`QUIET_DB`] below their speech `level`.
pub fn too_quiet(pcm: &[f32], level: f32) -> bool {
    let frames = frame_db(pcm);
    !frames.is_empty() && frames.into_iter().fold(f32::MIN, f32::max) < level - QUIET_DB
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hints() -> Vec<String> {
        ["Luvee", "Decks", "Deckolino", "Sunlinx"].iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_word_from_the_list_on_a_cough_goes() {
        let p = Plan { hints: false, voiced_ms: 0 };
        assert_eq!(keep("Luvee", &p, &hints(), "auto", Some("we printed them all")), "");
        assert_eq!(keep("Luvee.", &p, &hints(), "auto", None), "");
    }

    #[test]
    fn a_word_from_the_list_said_with_a_voice_stays() {
        let p = Plan { hints: true, voiced_ms: 600 };
        assert_eq!(keep("Luvee.", &p, &hints(), "auto", None), "Luvee.");
        assert_eq!(keep("Did the Luvee lights come?", &p, &hints(), "auto", None), "Did the Luvee lights come?");
    }

    #[test]
    fn clock_times_and_zeros_go() {
        let p = Plan { hints: false, voiced_ms: 120 };
        for t in ["00", "00:00", "0:00 - 0:03", "...", "0."] {
            assert_eq!(keep(t, &p, &hints(), "auto", None), "", "{t}");
        }
        assert_eq!(keep("15.", &p, &hints(), "auto", None), "15.");
        assert_eq!(keep("1, 2, 3.", &p, &hints(), "auto", None), "1, 2, 3.");
    }

    #[test]
    fn goodbyes_said_on_a_call_stay() {
        let spoken = Plan { hints: true, voiced_ms: 400 };
        assert_eq!(keep("Thank you.", &spoken, &hints(), "auto", None), "Thank you.");
        assert_eq!(keep("Bye.", &spoken, &hints(), "auto", None), "Bye.");
        let silent = Plan { hints: false, voiced_ms: 0 };
        assert_eq!(keep("Thank you.", &silent, &hints(), "auto", None), "");
    }

    /// A voice: a 140 Hz buzz with its overtones, rising and falling
    /// four times a second like syllables, over the room's hiss.
    fn voice(secs: f32, gain: f32) -> Vec<f32> {
        let n = (secs * RATE as f32) as usize;
        let mut seed = 3u32;
        (0..n)
            .map(|i| {
                let t = i as f32 / RATE as f32;
                let buzz: f32 = (1..6).map(|k| (std::f32::consts::TAU * 140.0 * k as f32 * t).sin() / k as f32).sum();
                let env = (0.5 + 0.5 * (std::f32::consts::TAU * 4.0 * t).sin()).max(0.0);
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let hiss = ((seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0) * 0.002;
                buzz * env * gain + hiss
            })
            .collect()
    }

    /// The room alone: hiss, and a key click now and then.
    fn room(secs: f32) -> Vec<f32> {
        let mut v = voice(secs, 0.0);
        let len = v.len();
        for at in (RATE as usize / 3..len).step_by(RATE as usize / 2) {
            for (k, x) in v[at..(at + 40).min(len)].iter_mut().enumerate() {
                *x += if k % 2 == 0 { 0.2 } else { -0.2 } * (1.0 - k as f32 / 40.0);
            }
        }
        v
    }

    #[test]
    fn the_word_list_goes_only_with_a_voice() {
        let floor = dsp::noise_floor(&room(3.0), RATE);
        let talk = plan(&voice(1.5, 0.1), floor);
        assert!(talk.hints && talk.voiced_ms >= 300, "{talk:?}");
        let clicks = plan(&room(1.5), floor);
        assert!(!clicks.hints && clicks.voiced_ms < SPOKEN_MS, "{clicks:?}");
    }

    #[test]
    fn floors_learn_the_quietest_level_heard() {
        let mut f = Floors::default();
        let mut loud = voice(6.0, 0.1);
        loud.extend(room(6.0));
        f.learn(Side::Me, &loud);
        let quiet = f.get(Side::Me);
        assert!(quiet > 0.0 && quiet < 0.01, "{quiet}");
        f.learn(Side::Me, &voice(6.0, 0.2));
        assert_eq!(f.get(Side::Me), quiet, "talking never raises the floor");
        assert_eq!(f.get(Side::Them), 0.0);
    }

    #[test]
    fn a_line_in_another_alphabet_goes_once_the_call_is_in_english() {
        let p = Plan { hints: false, voiced_ms: 300 };
        assert_eq!(keep("ありがとうございました。", &p, &hints(), "auto", Some("so we finished the deck today")), "");
    }

    #[test]
    fn a_quiet_yeah_under_loud_talk_is_too_quiet() {
        let tone = |amp: f32, secs: f32| -> Vec<f32> {
            (0..(secs * RATE as f32) as usize).map(|i| amp * (i as f32 * 0.07).sin()).collect()
        };
        // Talking at about -17 dB for 3 s sets the level.
        let talk = tone(0.2, 3.0);
        let level = speech_level(frame_db(&talk)).unwrap();
        assert!((level + 17.0).abs() < 1.0, "{level}");
        // A "yeah" 30 dB under it is noise; one 15 dB under is a quiet yeah.
        assert!(too_quiet(&tone(0.2 * 10f32.powf(-1.5), 0.8), level));
        assert!(!too_quiet(&tone(0.2 * 10f32.powf(-0.75), 0.8), level));
        // Without 2 s of talking there's no level to go by.
        assert!(speech_level(frame_db(&tone(0.2, 1.5))).is_none());
        assert!(is_short("Yeah.") && is_short("Oh, okay.") && !is_short("Is it co-op or could we play?"));
    }
}
