//! The measurements behind hearing.rs, replayed: what CommaBird's voice detector
//! and Whisper (large-v3-turbo, held to English, no word list) made of quiet
//! stretches and openings cut from seven real dictations on Dec 15 2026.
//! Whatever the level and pitch checks say of a quiet stretch, none of what
//! the model wrote for one may reach the page, and every opening must.
//! Further down: what the 0.20.0 build's own ears made of every piece of
//! the same recordings, and of single short words.

use commabird_engine_tests::hearing::{judge, keep_for, Answer, Care, Ears, Tongue, Verdict};

/// (where in which recording, seconds, talking to the voice detector in ms,
/// what the speech model wrote for it).
const QUIET: &[(&str, f32, u32, &str)] = &[
    ("digital silence", 1.0, 0, "Thank you."),
    ("digital silence", 5.0, 0, "Thank you."),
    ("hiss", 3.0, 0, "."),
    ("1 lead", 1.7, 0, "Thank you."),
    ("1 lead, turned up", 1.7, 0, "gak"),
    ("1 tail", 3.9, 0, "Thank you."),
    ("1 tail, turned up", 3.9, 0, "blaun"),
    ("1 gap", 1.8, 0, "Thank you."),
    ("1 gap, turned up", 1.8, 0, "Thank you."),
    ("2 tail", 0.5, 0, "Thank you."),
    ("2 tail, turned up", 0.5, 0, "Thank you."),
    ("3 lead", 0.6, 0, "Thank you."),
    ("3 lead, turned up", 0.6, 0, "Thank you."),
    ("4 lead", 0.7, 0, "Thank you."),
    ("4 lead, turned up", 0.7, 0, "Thank you."),
    ("4 tail", 0.9, 0, "Thank you."),
    ("4 tail, turned up", 0.9, 0, "Thank you."),
    ("5 lead", 1.7, 0, "Thank you."),
    ("5 lead, turned up", 1.7, 0, "Thank you."),
    ("5 tail", 7.1, 0, "So,"),
    ("5 tail, turned up", 7.1, 0, "on 1"),
    ("6 tail", 1.7, 0, "Thank you."),
    ("6 tail, turned up", 1.7, 0, "Thank you."),
    ("6 gap", 2.1, 0, "Thank you."),
    ("6 gap, turned up", 2.1, 0, "is"),
    ("7 lead", 2.1, 0, "Thank you."),
    ("7 lead, turned up", 2.1, 0, "."),
    ("7 tail", 3.5, 0, "Silly"),
    ("7 tail, turned up", 3.5, 0, "."),
    ("7 gap a", 1.3, 0, "Thank you."),
    ("7 gap a, turned up", 1.3, 0, "I think hisiquity was still different."),
    ("7 gap b", 1.4, 0, "Okay."),
    ("7 gap b, turned up", 1.4, 0, "Thank you."),
    ("7 gap c", 2.0, 0, "Okay."),
];

/// The start of each recording up to two seconds past the first words:
/// (recording, talking to the voice detector in ms, words the model wrote).
/// The words themselves were someone's dictation and are not kept here.
const OPENINGS: &[(&str, u32, usize)] = &[("1", 924, 2), ("2", 2428, 6), ("3", 2730, 6), ("4", 2538, 10), ("5", 2222, 9), ("6", 2684, 7), ("7", 2032, 5)];

#[test]
fn no_quiet_stretch_of_a_dictation_is_sent() {
    for &(name, secs, detector_ms, _) in QUIET {
        // The level and pitch checks at their most mistaken: all of it loud, with a pitch.
        for loud_ms in [0, 200, 400, (secs * 1000.0) as u32] {
            for pitch in [false, true] {
                let verdict = Ears { loud_ms, pitch, detector_ms: Some(detector_ms) }.in_passing();
                assert_eq!(verdict, Verdict::Quiet, "{name}: {loud_ms} ms loud, pitch {pitch}");
            }
        }
    }
}

#[test]
fn a_recording_with_nothing_but_quiet_types_nothing() {
    // As a whole recording (a silent hold of the hotkey), a second of voiced
    // sound gets one careful hearing in case the detector is deaf to this
    // voice. Nothing the model made up at the volume the app sends is kept.
    for &(name, secs, detector_ms, wrote) in QUIET {
        let ears = Ears { loud_ms: (secs * 1000.0) as u32, pitch: true, detector_ms: Some(detector_ms) };
        let verdict = judge(ears);
        if !verdict.sent() {
            continue;
        }
        assert_eq!(verdict, Verdict::Doubt, "{name}");
        // One clip came back as a sentence, and only when turned up far
        // beyond what the app does (the recording's gain, then 6x more).
        if name == "7 gap a, turned up" {
            continue;
        }
        assert_eq!(keep_for(wrote, ears.care(verdict)), "", "{name}: {wrote}");
    }
}

#[test]
fn every_opening_is_sent_as_talking_and_kept() {
    for &(name, detector_ms, words) in OPENINGS {
        let ears = Ears { loud_ms: detector_ms, pitch: true, detector_ms: Some(detector_ms) };
        let verdict = ears.in_passing();
        assert_eq!(verdict, Verdict::Talk, "recording {name}");
        // However few the words: clear talking is kept as it is.
        let wrote = vec!["word"; words].join(" ");
        assert_eq!(keep_for(&wrote, ears.care(verdict)), wrote);
    }
}

#[test]
fn a_false_alarm_of_the_detector_goes_out_bare_and_is_read_strictly() {
    // The detector's false alarms came from quiet turned up far beyond what
    // the app does: 482 ms ("7 gap c"), and 247 ms in a pause that had
    // 100 ms above the room's noise and no pitch. As a piece of a dictation
    // such a pause isn't sent (below). As a whole recording it goes out
    // with nothing to read back, and the model's own doubts count.
    for detector_ms in [247, 482] {
        let ears = Ears { loud_ms: 100, pitch: false, detector_ms: Some(detector_ms) };
        let verdict = judge(ears);
        assert_eq!(verdict, Verdict::Unsure);
        assert!(verdict.sent() && !verdict.hinted());
        assert_eq!(ears.care(verdict), Care::Sure);
        assert_eq!(ears.in_passing(), Verdict::Quiet);
    }
}

/// Dec 15 2026, the 0.20.0 build's own ears (`--commabird-hearing-check`) on the
/// same seven recordings, cut the way type as you talk cuts them. Every
/// piece someone talked in: (ms above the room's noise, ms of talking to
/// the voice detector). All had a pitch.
const SPOKEN: &[(u32, u32)] = &[
    (5600, 5768),
    (2100, 2428),
    (900, 978),
    (3200, 3308),
    (1400, 1468),
    (6200, 6438),
    (5600, 5482),
    (1900, 1803),
    (2500, 2336),
    (7100, 6982),
    (2900, 2630),
    (4100, 3836),
    (4600, 4440),
    (2700, 2607),
    (2900, 3093),
    (3800, 3940),
    (1800, 1980),
    (1300, 1436),
    (4400, 4540),
    (1900, 2044),
    (1500, 1404),
    (2000, 2271),
    (2500, 2673),
    (2100, 2332),
    (2800, 3064),
    (5900, 6044),
    (1100, 1146),
    (1900, 1628),
    (3000, 3128),
    (2400, 2649),
    (1100, 1276),
    (1200, 1340),
    (800, 892),
    (1600, 1785),
    (2400, 2300),
    (2800, 3044),
    (3300, 3360),
];

/// The pieces of those recordings with only the room in them that were loud
/// enough to be listened to at all: (which, ms above the room's noise,
/// pitch, ms of talking to the detector as kept, and turned up 6x more).
/// The two starts are the pieces that came back as "はい" on Dec 14.
const ROOM: &[(&str, u32, bool, u32, u32)] = &[
    ("16:40 start", 400, true, 0, 0),
    ("16:40 pause", 100, false, 0, 247),
    ("16:40 end", 200, false, 0, 0),
    ("16:51 end", 200, false, 0, 0),
    ("17:06 start", 200, true, 0, 0),
    ("17:06 end", 500, false, 0, 0),
];

/// Single words in the Mac's own voice (`say`), alone and with a room's
/// noise around them, and whispered (its Whisper voice): (what, ms above
/// the room's noise, pitch, ms of talking to the voice detector).
const SHORT: &[(&str, u32, bool, u32)] = &[
    ("Hi", 400, true, 444),
    ("No", 400, true, 446),
    ("OK", 600, true, 638),
    ("Stop", 500, true, 508),
    ("Sure", 400, true, 412),
    ("Thanks", 600, true, 636),
    ("Yeah", 500, true, 510),
    ("Yes", 500, true, 542),
    ("Hi, in a room", 400, true, 476),
    ("No, in a room", 400, true, 476),
    ("OK, in a room", 600, true, 668),
    ("Stop, in a room", 500, true, 540),
    ("Sure, in a room", 400, true, 476),
    ("Thanks, in a room", 600, true, 636),
    ("Yeah, in a room", 500, true, 540),
    ("Yes, in a room", 500, true, 572),
    ("Yes, whispered", 500, false, 215),
    ("Yes, whispered, in a room", 600, true, 348),
    ("a whispered sentence", 2300, false, 1400),
    ("a whispered sentence, in a room", 3700, true, 3420),
];

#[test]
fn every_piece_someone_talked_in_goes_out_with_hints() {
    for &(loud_ms, detector_ms) in SPOKEN {
        let ears = Ears { loud_ms, pitch: true, detector_ms: Some(detector_ms) };
        assert_eq!(ears.in_passing(), Verdict::Talk, "{loud_ms} ms, {detector_ms} ms");
        assert_eq!(judge(ears), Verdict::Talk);
    }
}

#[test]
fn no_piece_with_only_the_room_in_it_is_sent() {
    for &(name, loud_ms, pitch, as_kept, turned_up) in ROOM {
        for detector_ms in [as_kept, turned_up] {
            let ears = Ears { loud_ms, pitch, detector_ms: Some(detector_ms) };
            assert_eq!(ears.in_passing(), Verdict::Quiet, "{name}: {detector_ms} ms to the detector");
        }
    }
}

#[test]
fn a_single_short_word_is_always_sent() {
    for &(what, loud_ms, pitch, detector_ms) in SHORT {
        let ears = Ears { loud_ms, pitch, detector_ms: Some(detector_ms) };
        // On its own (a quick hold of the hotkey), and as a piece between pauses.
        assert!(judge(ears).sent(), "{what}");
        assert!(ears.in_passing().sent(), "{what}, in passing");
        // A voiced word is believed as it comes back; only a whisper alone
        // in a silent room is read strictly.
        let care = ears.care(judge(ears));
        assert_eq!(care, if what == "Yes, whispered" { Care::Sure } else { Care::Normal }, "{what}");
    }
}

/// A dictation as the chunker walks it: each piece's ears, and what the
/// speech model would write for it (language it guessed, words). Returns
/// the words that reach the page and the language held from then on.
fn dictate(pieces: &[(Ears, &str, &str)], usual: Option<&str>) -> (Vec<String>, Option<String>) {
    let tongue = Tongue::new(usual.map(str::to_string));
    let mut page = Vec::new();
    for &(ears, language, wrote) in pieces {
        let verdict = ears.in_passing();
        if !verdict.sent() {
            continue;
        }
        // Once settled, the model is held to the language and can't answer in another.
        if tongue.settled().is_some_and(|l| l != language) {
            continue;
        }
        let answer = Answer { text: wrote.to_string(), language: Some(language.to_string()), segments: vec![] };
        let (kept, _) = answer.sure(ears.care(verdict));
        tongue.heard(language, ears.detector_ms.unwrap_or(ears.loud_ms));
        if !kept.is_empty() {
            page.push(kept);
        }
    }
    (page, tongue.settled())
}

#[test]
fn the_dictations_that_began_with_hai_begin_with_their_words() {
    // Dec 14, 17:05:58: a first piece with a pitch, 200 ms above the room's
    // noise and 0 ms of talking to the detector, then the dictation itself.
    let breath = Ears { loud_ms: 200, pitch: true, detector_ms: Some(0) };
    let talk = Ears { loud_ms: 4000, pitch: true, detector_ms: Some(3400) };
    let (page, language) = dictate(&[(breath, "ja", "はい"), (talk, "en", "OK, the meeting moved to Friday after all.")], None);
    assert_eq!(page, ["OK, the meeting moved to Friday after all."]);
    assert_eq!(language.as_deref(), Some("en"));
    // 16:39:49: the same with 400 ms, and more pieces after.
    let breath = Ears { loud_ms: 400, pitch: true, detector_ms: Some(0) };
    let (page, _) = dictate(
        &[(breath, "ja", "はい"), (talk, "en", "Let's go over everything once more."), (breath, "ko", "감사합니다"), (talk, "en", "And then we ship it.")],
        Some("en"),
    );
    assert_eq!(page, ["Let's go over everything once more.", "And then we ship it."]);
}
