//! What counts as heard: one rule for every way a dictation's audio reaches
//! a speech model (a piece cut at a pause, the last piece, a whole
//! recording, the live preview). No words without a voice behind them.
//!
//! Why this exists. A speech model answers any audio with words. Measured on
//! Dec 15 2026 with Whisper large-v3-turbo on 31 quiet stretches cut from
//! seven real dictations (the wait before the first word, the pauses, the
//! end) and on pure digital silence: it wrote words for every one, mostly
//! "Thank you.", also "gak", "blaun", "Silly", "Okay.". Its own no-speech
//! check let all of them through. With the language left to the model, such
//! words come out in whatever language it guesses ("はい",
//! "ありがとうございました。"); with spelling hints attached, it reads the
//! hints back. The voice detector heard 0 ms of talking in 30 of those 31
//! stretches, and 0.9 to 2.7 s in every stretch where someone spoke.
//!
//! Until then, audio with a pitch that the detector called no talking was
//! still sent "in case it was a whisper", and each made-up word that came
//! back was met with one more rule about text. Both dictations that began
//! with "はい" on Dec 14 began with such a piece. Here the audio decides
//! first ([`judge`]), the model's own numbers second ([`Answer::sure`]), and
//! a dictation keeps to one language ([`Tongue`]). The rules about text in
//! textflow.rs stay as the last line.
//!
//! Nothing here touches a microphone, a model or the app, so all of it runs
//! in apps/desktop/engine-tests.

use serde_json::Value;
use std::sync::Mutex;

/// What CommaBird's own ears made of a stretch of audio, before any speech
/// model hears it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ears {
    /// Milliseconds above the room's noise (dsp::voiced_ms).
    pub loud_ms: u32,
    /// A steady pitch, or loud sustained sound (dsp::heard_talking).
    pub pitch: bool,
    /// Milliseconds of talking to the voice detector, not counting the
    /// margin kept around it. `None` when the detector couldn't run (its
    /// model isn't downloaded yet, or it failed).
    pub detector_ms: Option<u32>,
}

/// What to do with a stretch of audio.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Nobody talked: it isn't sent, so nothing can be made up for it.
    Quiet,
    /// The detector heard no talking in over a second of voiced sound. It
    /// may be the detector that's wrong. For a whole recording the audio
    /// goes out bare (no hints, no context) and only a confident sentence
    /// is kept, so that a voice or microphone the detector is deaf to still
    /// gets its dictations. A piece of a longer recording isn't sent (see
    /// [`Ears::in_passing`]).
    Doubt,
    /// A little talking (a short word, or a cough the detector took for
    /// one), or no detector to ask: sent bare, kept where the model is sure.
    Unsure,
    /// Talking: sent with the spelling hints and the words before it.
    Talk,
}

/// The least the voice detector reports: shorter sounds aren't speech to it.
pub const DETECTOR_MIN_MS: u32 = 120;
/// From this much talking on, a stretch is plainly someone talking. Below
/// it the hints are held back: on Dec 15 the detector's one false alarm in
/// 42 quiet clips was 482 ms long, and the shortest real opening 924 ms.
pub const CLEAR_TALK_MS: u32 = 600;
/// A voiced sound this long that the detector calls no talking is worth one
/// bare request, in case the detector is deaf to this voice or microphone.
/// The pieces that came back as "はい" had 200 and 400 ms.
pub const DOUBT_LOUD_MS: u32 = 1_000;
/// With no detector: below this, nothing was said (dsp::MIN_TALK_MS).
pub const LOUD_MIN_MS: u32 = 100;
/// The least a word takes above the room's noise. The shortest words tried
/// on Dec 15 ("Hi", "No", "Sure", a whispered "Yes") had 400 ms or more; a
/// pause that the detector took for 247 ms of talking, once the piece was
/// turned up, had 100 ms and no pitch.
pub const WORD_LOUD_MS: u32 = 200;
/// A short reply that also commonly appears on silence needs more than a
/// detector blip. A keyboard and a squeak in the office recording produced
/// "Bye" and "Thank you" at 188 and 214 ms respectively.
pub const REPLY_MIN_MS: u32 = 300;

/// A whole recording can overrule a negative detector result only with
/// sustained pitch. A missing detector and detector-confirmed whispers
/// keep their existing routes, even without a measurable pitch.
pub fn judge_recording(e: Ears, pcm16: &[f32]) -> Verdict {
    match judge(e) {
        Verdict::Doubt if !crate::dsp::sustained_pitch(pcm16, e.loud_ms) => Verdict::Quiet,
        other => other,
    }
}

/// The initial verdict from the three measurements. A whole recording can
/// supply additional evidence for a doubtful result in [`judge_recording`].
pub fn judge(e: Ears) -> Verdict {
    match e.detector_ms {
        Some(ms) if ms >= CLEAR_TALK_MS => Verdict::Talk,
        Some(ms) if ms >= DETECTOR_MIN_MS => Verdict::Unsure,
        Some(_) if e.pitch && e.loud_ms >= DOUBT_LOUD_MS => Verdict::Doubt,
        Some(_) => Verdict::Quiet,
        None if e.loud_ms < LOUD_MIN_MS => Verdict::Quiet,
        None if e.pitch => Verdict::Talk,
        None => Verdict::Unsure,
    }
}

impl Ears {
    /// The verdict on a piece of a recording that is still going on.
    ///
    /// A doubt isn't worth a request there. When the detector hears talking
    /// anywhere else in the dictation, it isn't deaf, and the doubted piece
    /// was a hum or a breath; when it hears none at all, no piece is sent
    /// and the recording is judged once more as a whole ([`judge_recording`]).
    ///
    /// And a little talking to the detector needs the level or the pitch
    /// check to have heard something too. A piece is turned up on its own
    /// before the detector hears it, and in a piece with nothing but the
    /// room that can make talking out of a click (see [`WORD_LOUD_MS`]).
    pub fn in_passing(&self) -> Verdict {
        match judge(*self) {
            Verdict::Doubt => Verdict::Quiet,
            Verdict::Unsure if self.detector_ms.is_some() && !self.pitch && self.loud_ms < WORD_LOUD_MS => Verdict::Quiet,
            other => other,
        }
    }

    /// How much of the speech model's answer to believe for audio judged
    /// `verdict`.
    pub fn care(&self, verdict: Verdict) -> Care {
        match verdict {
            Verdict::Talk => Care::Normal,
            // A short word that the detector, the level and the pitch check
            // all heard ("Yes", "No"): believed like any talking. It still
            // goes out without the hints. A speech model's own numbers
            // don't tell made-up words from real ones well enough to throw
            // out a word that all of CommaBird's ears heard.
            Verdict::Unsure if self.pitch && self.loud_ms >= WORD_LOUD_MS => Care::Normal,
            Verdict::Unsure => Care::Sure,
            Verdict::Doubt | Verdict::Quiet => Care::Sentence,
        }
    }

    /// For the decision log (numbers only).
    pub fn describe(&self) -> String {
        format!(
            "{} ms above the room's noise, {}, {}",
            self.loud_ms,
            if self.pitch { "a pitch" } else { "no pitch" },
            match self.detector_ms {
                Some(ms) => format!("{ms} ms of talking to the voice detector"),
                None => "no voice detector".to_string(),
            }
        )
    }
}

/// How much of a speech model's answer to believe.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Care {
    /// Clear talking: only what the model itself marks as both silent and
    /// unsure is left out.
    #[default]
    Normal,
    /// Not clearly talking: what the model marks as silent or unsure is left out.
    Sure,
    /// The detector heard no talking: as [`Care::Sure`], and only a
    /// sentence counts. What a model makes up for such audio is short.
    Sentence,
}

impl Verdict {
    /// Whether the audio goes to the speech model at all.
    pub fn sent(self) -> bool {
        self != Verdict::Quiet
    }

    /// Whether it goes with the spelling hints and the words before it.
    pub fn hinted(self) -> bool {
        self == Verdict::Talk
    }
}

/// Whisper's own rule for a stretch with no speech in it: the first token
/// says "no speech" with more than this probability...
pub const NO_SPEECH_PROB: f32 = 0.6;
/// ...and the words it wrote anyway average below this log probability.
pub const UNSURE_LOGPROB: f32 = -1.0;
/// The fewest words [`Care::Sentence`] keeps.
pub const SENTENCE_WORDS: usize = 4;

/// One stretch of a Whisper answer, with the model's own numbers.
#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    pub text: String,
    /// Average log probability of its tokens (0 is certain).
    pub avg_logprob: f32,
    /// Probability that there is no speech in it.
    pub no_speech_prob: f32,
    /// How repetitive the text is (about 1.5 for speech, 2.4+ for a loop).
    pub compression_ratio: f32,
}

/// A speech model's answer: its words and, from servers that give them
/// (`response_format=verbose_json`), the language it heard and its numbers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Answer {
    pub text: String,
    /// As a code ("en"), when the server says.
    pub language: Option<String>,
    pub segments: Vec<Segment>,
}

impl Answer {
    /// From a transcription reply. A plain `{"text": …}` reply gives an
    /// answer with no language and no segments, which nothing is taken from.
    pub fn from_json(v: &Value) -> Answer {
        let num = |s: &Value, key: &str| s[key].as_f64().unwrap_or(0.0) as f32;
        Answer {
            text: v["text"].as_str().unwrap_or_default().to_string(),
            language: v["language"].as_str().and_then(language_code),
            segments: v["segments"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter(|s| s["text"].is_string())
                        .map(|s| Segment {
                            text: s["text"].as_str().unwrap_or_default().to_string(),
                            avg_logprob: num(s, "avg_logprob"),
                            no_speech_prob: num(s, "no_speech_prob"),
                            compression_ratio: num(s, "compression_ratio"),
                        })
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    fn doubtful(s: &Segment, care: Care) -> bool {
        let (silent, unsure) = (s.no_speech_prob > NO_SPEECH_PROB, s.avg_logprob < UNSURE_LOGPROB);
        match care {
            Care::Normal => silent && unsure,
            Care::Sure | Care::Sentence => silent || unsure,
        }
    }

    /// The words to keep, and how many segments were left out. With nothing
    /// left out the text is the server's own, untouched.
    pub fn sure(&self, care: Care) -> (String, usize) {
        let dropped = self.segments.iter().filter(|s| Self::doubtful(s, care)).count();
        let text = if dropped == 0 {
            self.text.trim().to_string()
        } else {
            let kept: Vec<&str> = self.segments.iter().filter(|s| !Self::doubtful(s, care)).map(|s| s.text.trim()).filter(|t| !t.is_empty()).collect();
            kept.join(" ")
        };
        (keep_for(&text, care), dropped)
    }

    /// How sure the model was of the whole answer: its segments' average
    /// log probability, longer segments counting for more. `None` without numbers.
    pub fn sureness(&self) -> Option<f32> {
        let weight = |s: &Segment| s.text.trim().chars().count().max(1) as f32;
        let total: f32 = self.segments.iter().map(weight).sum();
        (total > 0.0).then(|| self.segments.iter().map(|s| s.avg_logprob * weight(s)).sum::<f32>() / total)
    }

    /// For the decision log: the numbers, never the words.
    pub fn numbers(&self) -> String {
        if self.segments.is_empty() {
            return format!("{} words, language {}, no numbers from the server", words(&self.text), self.language.as_deref().unwrap_or("not said"));
        }
        let fold = |f: fn(&Segment) -> f32, pick: fn(f32, f32) -> f32, start: f32| self.segments.iter().map(f).fold(start, pick);
        format!(
            "{} words in {} segments, language {}, no-speech up to {:.2}, sureness down to {:.2}, repetition up to {:.1}",
            words(&self.text),
            self.segments.len(),
            self.language.as_deref().unwrap_or("not said"),
            fold(|s| s.no_speech_prob, f32::max, 0.0),
            fold(|s| s.avg_logprob, f32::min, 0.0),
            fold(|s| s.compression_ratio, f32::max, 0.0),
        )
    }
}

fn words(s: &str) -> usize {
    s.split_whitespace().count()
}

/// The part of [`Care`] that needs no numbers, for engines that give none:
/// [`Care::Sentence`] keeps a sentence or nothing.
pub fn keep_for(text: &str, care: Care) -> String {
    let text = text.trim();
    if care == Care::Sentence && words(text) < SENTENCE_WORDS {
        return String::new();
    }
    text.to_string()
}

/// Whisper's languages: code, then the names servers use for it.
const LANGUAGES: &[(&str, &[&str])] = &[
    ("en", &["english"]),
    ("zh", &["chinese", "mandarin"]),
    ("de", &["german"]),
    ("es", &["spanish", "castilian"]),
    ("ru", &["russian"]),
    ("ko", &["korean"]),
    ("fr", &["french"]),
    ("ja", &["japanese"]),
    ("pt", &["portuguese"]),
    ("tr", &["turkish"]),
    ("pl", &["polish"]),
    ("ca", &["catalan", "valencian"]),
    ("nl", &["dutch", "flemish"]),
    ("ar", &["arabic"]),
    ("sv", &["swedish"]),
    ("it", &["italian"]),
    ("id", &["indonesian"]),
    ("hi", &["hindi"]),
    ("fi", &["finnish"]),
    ("vi", &["vietnamese"]),
    ("he", &["hebrew"]),
    ("uk", &["ukrainian"]),
    ("el", &["greek"]),
    ("ms", &["malay"]),
    ("cs", &["czech"]),
    ("ro", &["romanian", "moldavian", "moldovan"]),
    ("da", &["danish"]),
    ("hu", &["hungarian"]),
    ("ta", &["tamil"]),
    ("no", &["norwegian"]),
    ("th", &["thai"]),
    ("ur", &["urdu"]),
    ("hr", &["croatian"]),
    ("bg", &["bulgarian"]),
    ("lt", &["lithuanian"]),
    ("la", &["latin"]),
    ("mi", &["maori"]),
    ("ml", &["malayalam"]),
    ("cy", &["welsh"]),
    ("sk", &["slovak"]),
    ("te", &["telugu"]),
    ("fa", &["persian"]),
    ("lv", &["latvian"]),
    ("bn", &["bengali"]),
    ("sr", &["serbian"]),
    ("az", &["azerbaijani"]),
    ("sl", &["slovenian"]),
    ("kn", &["kannada"]),
    ("et", &["estonian"]),
    ("mk", &["macedonian"]),
    ("br", &["breton"]),
    ("eu", &["basque"]),
    ("is", &["icelandic"]),
    ("hy", &["armenian"]),
    ("ne", &["nepali"]),
    ("mn", &["mongolian"]),
    ("bs", &["bosnian"]),
    ("kk", &["kazakh"]),
    ("sq", &["albanian"]),
    ("sw", &["swahili"]),
    ("gl", &["galician"]),
    ("mr", &["marathi"]),
    ("pa", &["punjabi", "panjabi"]),
    ("si", &["sinhala", "sinhalese"]),
    ("km", &["khmer"]),
    ("sn", &["shona"]),
    ("yo", &["yoruba"]),
    ("so", &["somali"]),
    ("af", &["afrikaans"]),
    ("oc", &["occitan"]),
    ("ka", &["georgian"]),
    ("be", &["belarusian"]),
    ("tg", &["tajik"]),
    ("sd", &["sindhi"]),
    ("gu", &["gujarati"]),
    ("am", &["amharic"]),
    ("yi", &["yiddish"]),
    ("lo", &["lao"]),
    ("uz", &["uzbek"]),
    ("fo", &["faroese"]),
    ("ht", &["haitian creole", "haitian"]),
    ("ps", &["pashto", "pushto"]),
    ("tk", &["turkmen"]),
    ("nn", &["nynorsk"]),
    ("mt", &["maltese"]),
    ("sa", &["sanskrit"]),
    ("lb", &["luxembourgish", "letzeburgesch"]),
    ("my", &["myanmar", "burmese"]),
    ("bo", &["tibetan"]),
    ("tl", &["tagalog"]),
    ("mg", &["malagasy"]),
    ("as", &["assamese"]),
    ("tt", &["tatar"]),
    ("haw", &["hawaiian"]),
    ("ln", &["lingala"]),
    ("ha", &["hausa"]),
    ("ba", &["bashkir"]),
    ("jw", &["javanese"]),
    ("su", &["sundanese"]),
    ("yue", &["cantonese"]),
];

/// A language as servers name it ("English", "english", "en", "en-US") as
/// Whisper's code for it ("en"). `None` for anything else.
pub fn language_code(name: &str) -> Option<String> {
    let name = name.trim().to_lowercase();
    let base = name.split(['-', '_']).next().unwrap_or_default();
    LANGUAGES
        .iter()
        .find(|(code, names)| *code == name || names.contains(&name.as_str()) || *code == base)
        .map(|(code, _)| code.to_string())
}

/// This much talking in one stretch settles a dictation's language: a
/// model's guess from less is the kind that came back as Japanese.
pub const LOCK_MS: u32 = 2_500;
/// A dictation's language is noted in History from this much talking in it.
const SPOKEN_MS: u32 = 2_000;

/// The language of one dictation, when Settings leave it to the speech
/// model ("auto"). Left to itself the model guesses again for every piece,
/// from as little as a breath. Here the first real stretch of talking
/// settles it, and every later piece is held to it; a guess that differs
/// from what this person usually dictates in is checked first ([`surer`]).
#[derive(Debug, Default)]
pub struct Tongue {
    usual: Option<String>,
    state: Mutex<TongueState>,
}

#[derive(Debug, Default)]
struct TongueState {
    settled: Option<String>,
    /// Talking heard per language, in milliseconds.
    heard: Vec<(String, u32)>,
}

impl Tongue {
    /// `usual`: the language of this person's last dictations, when known
    /// (see [`usual_language`]).
    pub fn new(usual: Option<String>) -> Tongue {
        Tongue { usual, state: Mutex::default() }
    }

    pub fn usual(&self) -> Option<&str> {
        self.usual.as_deref()
    }

    /// The language to hold the next request to, once settled.
    pub fn settled(&self) -> Option<String> {
        self.state.lock().ok().and_then(|s| s.settled.clone())
    }

    /// An answer in `language` was kept for `talk_ms` of talking.
    pub fn heard(&self, language: &str, talk_ms: u32) {
        let Ok(mut s) = self.state.lock() else { return };
        match s.heard.iter_mut().find(|(l, _)| l == language) {
            Some(entry) => entry.1 += talk_ms,
            None => s.heard.push((language.to_string(), talk_ms)),
        }
        if s.settled.is_none() && (talk_ms >= LOCK_MS || self.usual.as_deref() == Some(language)) {
            s.settled = Some(language.to_string());
        }
    }

    /// What the dictation was in, for History: the settled language, else
    /// the one most heard when that was enough to go by.
    pub fn spoken(&self) -> Option<String> {
        let s = self.state.lock().ok()?;
        s.settled.clone().or_else(|| s.heard.iter().filter(|(_, ms)| *ms >= SPOKEN_MS).max_by_key(|(_, ms)| *ms).map(|(l, _)| l.clone()))
    }
}

/// Whether an answer in `detected` should be asked for again in `usual`
/// before it is believed: the model guessed another language than this
/// person's dictations are in.
pub fn doubt_language(detected: Option<&str>, usual: Option<&str>) -> bool {
    matches!((detected, usual), (Some(d), Some(u)) if d != u)
}

/// The same audio heard twice: `open` in the language the model guessed,
/// `held` in the person's usual one. Whether to keep `open`: only when the
/// model was clearly surer of it, as it is when someone really did switch
/// languages (held to the wrong one, a model translates or flounders).
pub fn surer(open: &Answer, held: &Answer) -> bool {
    const MARGIN: f32 = 0.15;
    const AT_LEAST: f32 = -0.6;
    match (open.sureness(), held.sureness()) {
        (Some(o), Some(h)) => o >= h + MARGIN && o > AT_LEAST,
        // Held to the usual language the model heard nothing at all, and it
        // was sure of the other: someone talking in that one.
        (Some(o), None) => held.text.trim().is_empty() && o > AT_LEAST && words(&open.text) >= SENTENCE_WORDS,
        _ => false,
    }
}

/// What this person usually dictates in, from the languages noted on their
/// last dictations (newest first). `None` when there's nothing to go by, or
/// they use more than one: then no guess is second-guessed.
pub fn usual_language<'a>(recent: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let recent: Vec<&str> = recent.into_iter().take(8).collect();
    let top = recent.iter().max_by_key(|l| recent.iter().filter(|x| x == l).count())?;
    let count = recent.iter().filter(|x| *x == top).count();
    (count * 4 >= recent.len() * 3).then(|| top.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ears(loud_ms: u32, pitch: bool, detector_ms: Option<u32>) -> Ears {
        Ears { loud_ms, pitch, detector_ms }
    }

    #[test]
    fn the_pieces_that_came_back_as_japanese_are_not_sent() {
        // Dec 14, 16:39:49 and 17:05:58: "chunk with a pitch but 0 ms of
        // talking to the voice detector", 400 and 200 ms above the room's noise.
        assert_eq!(judge(ears(400, true, Some(0))), Verdict::Quiet);
        assert_eq!(judge(ears(200, true, Some(0))), Verdict::Quiet);
    }

    #[test]
    fn talking_is_sent_with_hints_and_a_short_sound_without() {
        // The seven real openings measured on Dec 15.
        for ms in [924, 2428, 2730, 2538, 2222, 2684, 2032] {
            assert_eq!(judge(ears(ms, true, Some(ms))), Verdict::Talk);
        }
        // The detector's one false alarm, and a quick "yes".
        assert_eq!(judge(ears(500, true, Some(482))), Verdict::Unsure);
        assert_eq!(judge(ears(300, false, Some(280))), Verdict::Unsure);
        assert!(!Verdict::Unsure.hinted() && Verdict::Unsure.sent());
        assert!(Verdict::Talk.hinted());
    }

    #[test]
    fn in_a_piece_a_little_talking_needs_a_level_or_a_pitch_behind_it() {
        // Dec 15: a pause, turned up until the detector heard talking in it.
        assert_eq!(judge(ears(100, false, Some(247))), Verdict::Unsure);
        assert_eq!(ears(100, false, Some(247)).in_passing(), Verdict::Quiet);
        assert_eq!(ears(0, false, Some(590)).in_passing(), Verdict::Quiet);
        // A whispered "Yes", and a quick voiced word the level check missed.
        assert_eq!(ears(500, false, Some(215)).in_passing(), Verdict::Unsure);
        assert_eq!(ears(WORD_LOUD_MS, false, Some(215)).in_passing(), Verdict::Unsure);
        assert_eq!(ears(100, true, Some(300)).in_passing(), Verdict::Unsure);
        // Clear talking stands on the detector alone.
        assert_eq!(ears(0, false, Some(CLEAR_TALK_MS)).in_passing(), Verdict::Talk);
        // Without a detector the level and pitch are all there is.
        assert_eq!(ears(100, false, None).in_passing(), Verdict::Unsure);
    }

    #[test]
    fn a_short_word_all_ears_heard_is_believed_like_talking() {
        // "Yes": 500 ms above the room's noise, a pitch, 542 ms to the detector.
        let yes = ears(500, true, Some(542));
        assert_eq!(judge(yes), Verdict::Unsure);
        assert_eq!(yes.care(Verdict::Unsure), Care::Normal);
        assert!(!judge(yes).hinted());
        // Whispered (no pitch), or a sound only the detector made talking of: read strictly.
        assert_eq!(ears(500, false, Some(215)).care(Verdict::Unsure), Care::Sure);
        assert_eq!(ears(100, true, Some(300)).care(Verdict::Unsure), Care::Sure);
        assert_eq!(ears(100, false, Some(247)).care(Verdict::Unsure), Care::Sure);
        assert_eq!(ears(900, false, None).care(Verdict::Unsure), Care::Sure);
        assert_eq!(ears(3000, true, Some(2900)).care(Verdict::Talk), Care::Normal);
        assert_eq!(ears(0, false, Some(0)).care(Verdict::Quiet), Care::Sentence);
    }

    #[test]
    fn a_long_voiced_sound_the_detector_missed_gets_one_careful_hearing() {
        assert_eq!(judge(ears(1300, true, Some(0))), Verdict::Doubt);
        assert_eq!(judge(ears(1300, false, Some(0))), Verdict::Quiet);
        // Only for a whole recording: a piece of one isn't sent on a doubt.
        assert_eq!(ears(1300, true, Some(0)).in_passing(), Verdict::Quiet);
        assert_eq!(ears(300, false, Some(280)).in_passing(), Verdict::Unsure);
        assert_eq!(ears(2000, true, Some(1900)).in_passing(), Verdict::Talk);
        assert_eq!(ears(1300, true, Some(0)).care(Verdict::Doubt), Care::Sentence);
        // What Whisper wrote for quiet clips is never a sentence.
        for made_up in ["Thank you.", "Okay.", "gak", "blaun", "Silly", "So,", "on 1", "is", ".", "はい", "ありがとうございました。"] {
            assert_eq!(keep_for(made_up, Care::Sentence), "", "{made_up}");
        }
        assert_eq!(keep_for("Okay, the meeting moved to Friday.", Care::Sentence), "Okay, the meeting moved to Friday.");
        assert_eq!(keep_for("Thank you.", Care::Sure), "Thank you.");
    }

    #[test]
    fn without_a_detector_the_level_and_pitch_decide() {
        assert_eq!(judge(ears(0, false, None)), Verdict::Quiet);
        assert_eq!(judge(ears(90, true, None)), Verdict::Quiet);
        assert_eq!(judge(ears(800, true, None)), Verdict::Talk);
        assert_eq!(judge(ears(800, false, None)), Verdict::Unsure);
    }

    fn groq_reply() -> Value {
        json!({
            "task": "transcribe", "language": "English", "duration": 6.2,
            "text": " Okay, the meeting moved to Friday. Thank you.",
            "segments": [
                { "id": 0, "start": 0.0, "end": 3.1, "text": " Okay, the meeting moved to Friday.", "avg_logprob": -0.21, "compression_ratio": 1.1, "no_speech_prob": 0.01 },
                { "id": 1, "start": 3.1, "end": 6.2, "text": " Thank you.", "avg_logprob": -1.3, "compression_ratio": 0.6, "no_speech_prob": 0.84 }
            ]
        })
    }

    #[test]
    fn reads_a_verbose_reply_and_leaves_out_what_the_model_marks_as_silence() {
        let a = Answer::from_json(&groq_reply());
        assert_eq!(a.language.as_deref(), Some("en"));
        assert_eq!(a.segments.len(), 2);
        assert_eq!(a.sure(Care::Normal), ("Okay, the meeting moved to Friday.".to_string(), 1));
        assert!(!a.numbers().contains("Okay"), "the log line holds no words: {}", a.numbers());
    }

    #[test]
    fn care_decides_how_much_doubt_is_enough() {
        // Silent to the model, but it was sure of the words: only left out with care.
        let mut v = groq_reply();
        v["segments"][1]["avg_logprob"] = json!(-0.3);
        let a = Answer::from_json(&v);
        assert_eq!(a.sure(Care::Normal), ("Okay, the meeting moved to Friday. Thank you.".to_string(), 0));
        assert_eq!(a.sure(Care::Sure), ("Okay, the meeting moved to Friday.".to_string(), 1));
    }

    #[test]
    fn a_plain_reply_is_kept_as_it_is() {
        let a = Answer::from_json(&json!({ "text": " Hello there. " }));
        assert_eq!((a.language.clone(), a.segments.len()), (None, 0));
        assert_eq!(a.sure(Care::Sure), ("Hello there.".to_string(), 0));
        assert_eq!(a.sureness(), None);
    }

    #[test]
    fn language_names_and_codes() {
        for (given, code) in [("English", "en"), ("english", "en"), ("en", "en"), ("en-US", "en"), ("Japanese", "ja"), ("Cantonese", "yue"), ("pt_BR", "pt")] {
            assert_eq!(language_code(given).as_deref(), Some(code), "{given}");
        }
        assert_eq!(language_code("auto"), None);
        assert_eq!(language_code(""), None);
    }

    #[test]
    fn a_dictation_settles_on_one_language() {
        let t = Tongue::new(None);
        assert_eq!(t.settled(), None);
        // A short piece doesn't settle it, a real stretch does.
        t.heard("ja", 300);
        assert_eq!(t.settled(), None);
        t.heard("en", 3200);
        assert_eq!(t.settled().as_deref(), Some("en"));
        t.heard("fr", 5000);
        assert_eq!(t.settled().as_deref(), Some("en"));
        assert_eq!(t.spoken().as_deref(), Some("en"));
    }

    #[test]
    fn the_usual_language_settles_it_at_once() {
        let t = Tongue::new(Some("en".into()));
        t.heard("en", 400);
        assert_eq!(t.settled().as_deref(), Some("en"));
        // Too little to note in History when nothing settled.
        let t = Tongue::new(None);
        t.heard("en", 900);
        assert_eq!(t.spoken(), None);
    }

    fn answer(text: &str, logprob: f32) -> Answer {
        Answer { text: text.into(), language: None, segments: vec![Segment { text: text.into(), avg_logprob: logprob, no_speech_prob: 0.05, compression_ratio: 1.2 }] }
    }

    #[test]
    fn a_guessed_language_is_kept_only_when_the_model_was_clearly_surer() {
        assert!(doubt_language(Some("ja"), Some("en")));
        assert!(!doubt_language(Some("en"), Some("en")));
        assert!(!doubt_language(Some("ja"), None));
        assert!(!doubt_language(None, Some("en")));
        // English heard as another language: held to English it reads well.
        assert!(!surer(&answer("Oké, de vergadering is vrijdag.", -0.7), &answer("Okay, the meeting moved to Friday.", -0.2)));
        // Someone who usually dictates in English, speaking Spanish.
        assert!(surer(&answer("Hola, ¿qué tal estás hoy?", -0.15), &answer("Hello, how are you today?", -0.55)));
        // No numbers to compare: the usual language stands.
        let plain = |t: &str| Answer { text: t.into(), ..Default::default() };
        assert!(!surer(&plain("はい"), &plain("Yeah.")));
    }

    #[test]
    fn the_usual_language_needs_most_dictations_to_agree() {
        assert_eq!(usual_language(["en", "en", "en", "en"]).as_deref(), Some("en"));
        assert_eq!(usual_language(["en"]).as_deref(), Some("en"));
        assert_eq!(usual_language(["en", "es", "en", "es"]), None);
        assert_eq!(usual_language(["en", "en", "en", "ja"]).as_deref(), Some("en"));
        assert_eq!(usual_language(Vec::<&str>::new()), None);
    }
}
