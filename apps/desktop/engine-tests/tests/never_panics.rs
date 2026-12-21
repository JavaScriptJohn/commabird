//! The release app is built with `panic = "abort"`: a panic anywhere quits
//! CommaBird on the spot. The text rules see whatever a speech model, a cleanup
//! model or another app's text box hands them, so they run here on many
//! random strings (accents, CJK, emoji, joiners, right-to-left, odd
//! punctuation) and must never panic.

use commabird_engine_tests::{callask, calllines, config, context, dsp, learn, natural, textflow};
use unicode_segmentation::UnicodeSegmentation;

/// Small and seeded, so a failure always comes back the same way.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

const PIECES: &[&str] = &[
    "the", "Luvee", "Decks", "Deckolino's", "ETWinterford", "Xubuntu", "e-mail", "Node.js", "O'Brien", "don’t", "a", "I",
    "ありがとうございました", "。", "！", "？", "「", "」", "你好", "世界", "Привет", "мир", "مرحبا", "שלום", "é", "e\u{301}",
    "👍", "👨‍👩‍👧", "🇺🇸", "\u{200d}", "\u{feff}", "\u{2063}", "ß", "ﬁ", "İ", "ǅ", "...", "..", "…", ".", ",", "?", "!", "?!",
    ";", ":", "-", "—", "\"", "'", "’", "(", ")", "[", "]", "[1]", "[1, 3]", "【2】", "【", "】", "<dictation>", "\n", "\t",
    " ", "  ", "[BLANK_AUDIO]", "Thank you.", "Yeah.", "scratch that", "12", "3.5", "$4", "%", "&", "*", "_", "\\", "/",
    "\u{0}", "\u{7f}", "\u{10ffff}", "\r\n", "\u{a0}", "\u{200b}", "\u{301}", "🇨",
];

fn text(r: &mut Rng) -> String {
    let n = r.below(14);
    let mut s = String::new();
    for _ in 0..n {
        s.push_str(PIECES[r.below(PIECES.len())]);
        if r.below(3) > 0 {
            s.push(' ');
        }
    }
    s
}

fn words(r: &mut Rng) -> Vec<String> {
    (0..r.below(5)).map(|_| text(r).trim().to_string()).collect()
}

#[test]
fn text_rules_never_panic() {
    let mut r = Rng(0x5eed_1234_abcd_0001);
    let mut cfg = config::NativeConfig::default();
    let langs = ["auto", "en", "ja", "ru", "zh", "ar", "he", "de", ""];
    for _ in 0..iterations() {
        let (a, b, c) = (text(&mut r), text(&mut r), text(&mut r));
        let terms = words(&mut r);
        let lang = langs[r.below(langs.len())];
        let ms = Some(r.below(5000) as u32);

        let _ = textflow::normalize(&a);
        let _ = textflow::word_count(&a);
        let _ = textflow::is_hallucination(&a);
        let _ = textflow::prompt_echo(&a, &terms);
        let _ = textflow::is_prompt_echo(&a, &terms, ms);
        let _ = textflow::strip_echo(&a, &terms, Some(&b), ms);
        let _ = textflow::strip_echo(&a, &terms, None, None);
        let _ = textflow::hint_near_start(&a, &terms);
        let _ = textflow::drop_read_back_lead(&a, &b, &terms);
        let _ = textflow::drop_stray_script(&a, lang, Some(&b));
        let _ = textflow::drop_stray_script(&a, lang, None);
        let parts = vec![a.clone(), b.clone(), c.clone()];
        let _ = textflow::join_parts(&parts);
        let mut j = textflow::Joiner::default();
        for p in &parts {
            let _ = j.push(p);
        }
        let _ = j.finish();
        let _ = textflow::whisper_prompt(&terms, Some(&b));
        let _ = textflow::repeats_context(&a, Some(&b));
        let _ = textflow::smooth_pauses(&a);
        let _ = textflow::accept_cleanup(&a, b.clone());
        cfg.dictionary.clone_from(&terms);
        let _ = natural::short_reply(&a);
        let _ = natural::mend_pause(&format!("We're not. {a} {c}"));
        let _ = natural::review(&a, b.clone(), &cfg);
        let _ = natural::review(&format!("{a} new paragraph {c}"), format!("{a}. {c}"), &cfg);
        let _ = textflow::dropped_words(&a, &b);
        let _ = textflow::content_words(&a);
        let _ = textflow::backspaces_for(&a);
        let _ = textflow::untyped_after(&parts, r.below(5));
        let rep = textflow::live_replacement(&a, &b, &c, r.below(2) == 0, r.below(2) == 0);
        // Editing a random live draft with a shared prefix must produce
        // exactly the final string without cutting through a grapheme.
        let draft = format!("{c}{a}");
        let polished = format!("{c}{b}");
        let patch = textflow::live_replacement(&draft, &polished, "", true, false);
        let kept = draft.graphemes(true).count().checked_sub(patch.erase).unwrap();
        let prefix: String = draft.graphemes(true).take(kept).collect();
        assert_eq!(prefix + &patch.text, polished);
        let seen = Some(textflow::live_text_state(&c, &a));
        let _ = textflow::end_plan(rep, seen, &b);
        let _ = textflow::looks_incomplete(&a, ms.unwrap_or(0));

        let _ = context::within_field(&a, &b);
        let _ = context::spot(Some(&a));
        let _ = context::fit(&a, Some(&b), &terms);
        let _ = context::fit(&a, None, &terms);
        let _ = context::pick_words(&a);

        let _ = learn::words(&a);
        let _ = learn::fixes(&a, &b, &terms);

        let _ = callask::tidy(&a, r.below(6));
        let _ = calllines::capitalized(&a);
    }
}

/// WAV bytes come from disk (kept dictations, a file to transcribe) and from
/// other tools: chunk lengths that run past the end, odd sizes and garbage
/// must read as some samples or none, never a panic.
#[test]
fn wav_reading_never_panics() {
    let mut r = Rng(0x5eed_1234_abcd_0002);
    let good = dsp::wav_of(&[0.25, -0.5, 0.75, 0.0]);
    for _ in 0..iterations() {
        let mut wav = if r.below(2) == 0 { good.clone() } else { Vec::new() };
        // Random bytes, sometimes a chunk header with a wild length.
        for _ in 0..r.below(64) {
            match r.below(4) {
                0 => wav.extend_from_slice(b"data"),
                1 => wav.extend_from_slice(&(r.next() as u32).to_le_bytes()),
                2 => wav.extend_from_slice(&[u8::MAX; 4]),
                _ => wav.push(r.next() as u8),
            }
        }
        wav.truncate(r.below(wav.len() + 1));
        let samples = dsp::wav_samples(&wav);
        if dsp::is_mono16_wav(&wav) {
            assert!(!samples.is_empty());
        }
        assert_eq!(samples.len(), dsp::wav_len(&wav));
    }
}

/// 20,000 strings by default; `COMMABIRD_FUZZ=1000000 cargo test --test never_panics` for a long run.
fn iterations() -> usize {
    std::env::var("COMMABIRD_FUZZ").ok().and_then(|v| v.parse().ok()).unwrap_or(20_000)
}
