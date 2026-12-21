//! A recorded call, simulated: two tracks (the mic and the computer's sound)
//! with a scripted conversation, once on headphones and once on speakers,
//! where the mic also hears the other side. The tracks go through the same
//! steps as the app (stretches of talking, turns, long turns cut, echo
//! dropped) with a fake speech-to-text that returns the words said in each
//! piece of audio. Every word must come out once, on the right side, in order.

use commabird_engine_tests::calllines::{self, Line, Side};
use commabird_engine_tests::calllive::Live;
use commabird_engine_tests::dsp;
use commabird_engine_tests::echo::EchoCanceller;

const RATE: usize = 16_000;

struct Said {
    side: Side,
    start: f32,
    end: f32,
    text: &'static str,
}

const SCRIPT: &[Said] = &[
    Said { side: Side::Them, start: 0.5, end: 4.5, text: "hi alex thanks for joining the call today" },
    Said { side: Side::Me, start: 5.2, end: 8.0, text: "happy to be here what is on the agenda" },
    Said { side: Side::Them, start: 9.0, end: 15.0, text: "first the launch date second the pricing for the new plan" },
    Said { side: Side::Me, start: 15.4, end: 17.0, text: "sounds good" },
    Said { side: Side::Them, start: 17.5, end: 19.0, text: "okay great" },
    Said { side: Side::Me, start: 21.0, end: 30.0, text: "let us start with the launch date i think friday works best for the team and our testers" },
    Said { side: Side::Them, start: 30.5, end: 31.2, text: "right" },
    Said { side: Side::Me, start: 31.6, end: 35.0, text: "then pricing can wait until next week" },
    // A long stretch of theirs, longer than one turn may run.
    Said {
        side: Side::Them,
        start: 36.0,
        end: 84.0,
        text: "fine by me so for next week i will bring the numbers from the beta the signups the retention after a week \
               and what people said in the survey about paying for the offline models and whether a yearly plan makes sense \
               for small teams or only for companies with more than ten seats which is what most of the feedback pointed to",
    },
    Said { side: Side::Me, start: 85.0, end: 87.0, text: "perfect talk then" },
];

/// Noise shaped like talking: syllables about four times a second.
fn speak(track: &mut [f32], start: f32, end: f32, gain: f32, seed: &mut u32) {
    let (a, b) = ((start * RATE as f32) as usize, (end * RATE as f32) as usize);
    for i in a..b.min(track.len()) {
        *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let noise = (*seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0;
        let t = (i - a) as f32 / RATE as f32;
        let env = 0.55 + 0.45 * (t * 4.0 * std::f32::consts::TAU).sin();
        track[i] += noise * env * 0.15 * gain;
    }
}

/// The two tracks for the script; on speakers the mic also hears the other
/// side, 40 ms late and at a third of the level.
fn tracks(speakers: bool) -> (Vec<f32>, Vec<f32>) {
    let len = 90 * RATE;
    let (mut me, mut them) = (vec![0.0f32; len], vec![0.0f32; len]);
    let mut seed = 7u32;
    // The room's own hiss on the mic.
    for v in me.iter_mut() {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        *v = ((seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0) * 0.002;
    }
    for s in SCRIPT {
        match s.side {
            Side::Me => speak(&mut me, s.start, s.end, 1.0, &mut seed),
            Side::Them => speak(&mut them, s.start, s.end, 1.0, &mut seed),
        }
    }
    if speakers {
        let lag = RATE * 40 / 1000;
        for i in lag..len {
            me[i] += them[i - lag] * 0.33;
        }
    }
    (me, them)
}

/// The fake speech-to-text: the words heard in samples `a..b` of a track.
/// Each script line's words are spread evenly over its time; a word is heard
/// where its middle falls. The mic hears the other side too on speakers.
fn heard(side: Side, speakers: bool, a: usize, b: usize) -> String {
    let (a, b) = (a as f32 / RATE as f32, b as f32 / RATE as f32);
    let mut out = Vec::new();
    for s in SCRIPT {
        let on_track = s.side == side || (speakers && side == Side::Me);
        if !on_track {
            continue;
        }
        let lag = if s.side != side { 0.04 } else { 0.0 };
        let words: Vec<&str> = s.text.split_whitespace().collect();
        let each = (s.end - s.start) / words.len() as f32;
        for (i, w) in words.iter().enumerate() {
            let mid = s.start + lag + each * (i as f32 + 0.5);
            if mid >= a && mid < b {
                out.push((mid, *w));
            }
        }
    }
    out.sort_by(|x, y| x.0.partial_cmp(&y.0).unwrap());
    out.into_iter().map(|(_, w)| w).collect::<Vec<_>>().join(" ")
}

fn run(speakers: bool) -> (Vec<Line>, usize) {
    let (me, them) = tracks(speakers);
    let me_spans = calllines::loud_spans(&me);
    let them_spans = calllines::loud_spans(&them);
    let mut lines = Vec::new();
    for t in calllines::turns(&me_spans, &them_spans) {
        let pcm = if t.side == Side::Me { &me } else { &them };
        for p in calllines::cut_long(t, pcm) {
            assert!(p.b - p.a <= calllines::TURN_MAX, "a piece runs {} s", (p.b - p.a) / RATE);
            let text = heard(p.side, speakers, p.a, p.b);
            lines.push(Line { side: p.side, start_ms: calllines::ms(p.a), end_ms: calllines::ms(p.b), text });
        }
    }
    calllines::drop_echo(calllines::in_order(lines))
}

/// Every side's words, in order, exactly as the script has them.
fn check(lines: &[Line]) {
    for side in [Side::Me, Side::Them] {
        let want: Vec<&str> = SCRIPT.iter().filter(|s| s.side == side).flat_map(|s| s.text.split_whitespace()).collect();
        let got: Vec<String> = lines.iter().filter(|l| l.side == side).flat_map(|l| l.text.split_whitespace().map(String::from)).collect();
        assert_eq!(got, want, "{side:?} side\nlines: {lines:#?}");
    }
    // Lines alternate as the conversation did: nobody's line starts before
    // the line it answers.
    for w in lines.windows(2) {
        assert!(w[0].start_ms <= w[1].start_ms);
    }
}

#[test]
fn headphones_give_one_line_per_turn() {
    let (lines, dropped) = run(false);
    assert_eq!(dropped, 0);
    check(&lines);
    // The script's first lines come out as they were said, one each.
    let first: Vec<(Side, &str)> = lines.iter().take(4).map(|l| (l.side, l.text.as_str())).collect();
    assert_eq!(
        first,
        vec![
            (Side::Them, "hi alex thanks for joining the call today"),
            (Side::Me, "happy to be here what is on the agenda"),
            (Side::Them, "first the launch date second the pricing for the new plan"),
            (Side::Me, "sounds good"),
        ]
    );
}

#[test]
fn speakers_echo_is_dropped_and_nothing_else() {
    let (lines, dropped) = run(true);
    assert!(dropped >= 4, "only {dropped} echoed lines dropped\n{lines:#?}");
    check(&lines);
}

/// The same call cut while it records (the live transcript): fed in quarter
/// seconds, looked at every second, each turn transcribed as it's handed
/// out. The detector judges loudness against each whole track's background,
/// as the after-the-call cut does.
fn run_live(speakers: bool) -> (Vec<Line>, usize, f32) {
    let (me, them) = tracks(speakers);
    let thr_me = dsp::voice_threshold(dsp::noise_floor(&me, RATE as u32));
    let thr_them = dsp::voice_threshold(dsp::noise_floor(&them, RATE as u32));
    let mut detect = |side: Side, pcm: &[f32]| calllines::loud_spans_over(pcm, if side == Side::Me { thr_me } else { thr_them });
    let mut live = Live::new(true);
    let mut lines = Vec::new();
    let mut latest = 0.0f32;
    let q = RATE / 4;
    let mut at = 0;
    let take = |pieces: Vec<commabird_engine_tests::calllive::Piece>, now: usize, lines: &mut Vec<Line>, latest: &mut f32| {
        for p in pieces {
            let t = p.turn;
            assert!(t.b - t.a <= calllines::TURN_MAX);
            *latest = latest.max((now.min(me.len()) - t.b) as f32 / RATE as f32);
            lines.push(Line { side: t.side, start_ms: calllines::ms(t.a), end_ms: calllines::ms(t.b), text: heard(t.side, speakers, t.a, t.b) });
        }
    };
    while at < me.len() {
        let end = (at + q).min(me.len());
        live.push(&me[at..end], &them[at..end]);
        at = end;
        if at % RATE == 0 {
            let pieces = live.step(&mut detect, false);
            take(pieces, at, &mut lines, &mut latest);
        }
    }
    let pieces = live.step(&mut detect, true);
    take(pieces, at, &mut lines, &mut latest);
    let (lines, dropped) = calllines::drop_echo(calllines::in_order(lines));
    (lines, dropped, latest)
}

#[test]
fn live_on_headphones_gives_the_same_lines() {
    let (live, dropped, latest) = run_live(false);
    assert_eq!(dropped, 0);
    check(&live);
    let (after, _) = run(false);
    // The same turns; only the long one may be cut at another quiet moment
    // (live settles talking after 30 s, so its pieces come out sooner).
    let turns = |ls: &[Line]| {
        let mut out: Vec<(Side, String)> = Vec::new();
        for l in ls {
            match out.last_mut() {
                Some((side, t)) if *side == l.side => *t = format!("{t} {}", l.text),
                _ => out.push((l.side, l.text.clone())),
            }
        }
        out
    };
    assert_eq!(turns(&live), turns(&after));
    // Every line came out within a few seconds of its end; a piece of long
    // talking within the ten seconds its cut is looked for in.
    assert!(latest <= 12.0, "a line came out {latest} s after it ended");
}

#[test]
fn live_on_speakers_drops_the_echo() {
    let (live, dropped, _) = run_live(true);
    assert!(dropped >= 4, "only {dropped} echoed lines dropped\n{live:#?}");
    check(&live);
}

/// On speakers with the echo canceller and noise suppressor first (as the
/// app records): the other side's voice is gone from the mic before the
/// turns are cut, so nearly nothing is left for the word check to drop.
#[test]
fn echo_canceller_takes_their_voice_off_the_mic() {
    let (me, them) = tracks(true);
    let mut ec = EchoCanceller::for_call(true);
    let mut clean = Vec::new();
    for (a, b) in me.chunks(RATE / 4).zip(them.chunks(RATE / 4)) {
        clean.extend(ec.process(a, b));
    }
    clean.extend(ec.finish());
    assert_eq!(clean.len(), me.len());
    // Their long stretch (36-84 s), where the mic hears only them.
    let rms = |v: &[f32]| (v.iter().map(|x| x * x).sum::<f32>() / v.len() as f32).sqrt();
    let (a, b) = (40 * RATE, 84 * RATE);
    let db = 20.0 * (rms(&me[a..b]) / rms(&clean[a..b])).log10();
    eprintln!("echo {db:.1} dB quieter");
    assert!(db >= 20.0, "echo only {db:.1} dB quieter");
    let me_spans = calllines::loud_spans(&clean);
    let them_spans = calllines::loud_spans(&them);
    let mut lines = Vec::new();
    for t in calllines::turns(&me_spans, &them_spans) {
        let pcm = if t.side == Side::Me { &clean } else { &them };
        for p in calllines::cut_long(t, pcm) {
            // The fake speech-to-text hears the echo only where the mic still has it.
            let text = heard(p.side, false, p.a, p.b);
            lines.push(Line { side: p.side, start_ms: calllines::ms(p.a), end_ms: calllines::ms(p.b), text });
        }
    }
    let mine = me_spans.len();
    let (lines, dropped) = calllines::drop_echo(calllines::in_order(lines));
    eprintln!("{mine} stretches of yours, {dropped} lines dropped");
    check(&lines);
    // Your five turns, not their echo: at most a stray stretch or two.
    let yours = lines.iter().filter(|l| l.side == Side::Me && !l.text.is_empty()).count();
    assert!(yours <= 7, "{lines:#?}");
}

/// Playing a call back from a line (the transcript's lines are clickable):
/// each line's time must point at its own words in the saved recording. The
/// call goes through the steps the app takes while recording (mic resampled
/// from 48 kHz in uneven buffers, the other side arriving in buffers of its
/// own size, the echo canceller on the mic, both tracks written to WAVs as
/// they come, the live cutter), and every line's audio must be exactly what
/// its track's file holds from the line's start time on.
#[test]
fn line_times_point_into_the_saved_recording() {
    use commabird_engine_tests::callaudio::{read_wav_range, wav_samples, Resampler, WavWriter};
    let (me, them) = tracks(true);
    let dir = std::env::temp_dir().join(format!("commabird-call-play-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (me_path, them_path) = (dir.join("me.wav"), dir.join("them.wav"));
    let mut me_w = WavWriter::create(&me_path, RATE as u32).unwrap();
    let mut them_w = WavWriter::create(&them_path, RATE as u32).unwrap();
    // The mic at 48 kHz (each sample three times, so averaging gives it back).
    let me48: Vec<f32> = me.iter().flat_map(|&v| [v, v, v]).collect();
    let mut rs = Resampler::new(48_000, RATE as u32);
    let mut ec = EchoCanceller::for_call(true);
    let mut live = Live::new(true);
    let mut detect = |_: Side, pcm: &[f32]| calllines::loud_spans_over(pcm, 0.01);
    let mut pieces = Vec::new();
    let (mut m_at, mut t_at, mut looked) = (0usize, 0usize, 0usize);
    let mut n = 0usize;
    while m_at < me48.len() || t_at < them.len() {
        // A quarter second, give or take: the devices' buffers never line up.
        n += 1;
        let m_take = (11_997 + (n * 7919) % 1_500).min(me48.len() - m_at);
        let t_take = (3_999 + (n * 104_729) % 900).min(them.len() - t_at);
        let mic = rs.push(&me48[m_at..m_at + m_take]);
        let th = them[t_at..t_at + t_take].to_vec();
        m_at += m_take;
        t_at += t_take;
        them_w.write(&th).unwrap();
        let mut clean = ec.process(&mic, &th);
        if m_at >= me48.len() && t_at >= them.len() {
            clean.extend(ec.finish());
        }
        me_w.write(&clean).unwrap();
        live.push(&clean, &th);
        if live.recorded() >= looked + RATE {
            looked = live.recorded();
            pieces.extend(live.step(&mut detect, false));
        }
    }
    pieces.extend(live.step(&mut detect, true));
    me_w.finish().unwrap();
    them_w.finish().unwrap();
    // Both tracks cover the whole call.
    assert_eq!(wav_samples(&me_path).unwrap() as usize, me.len());
    assert_eq!(wav_samples(&them_path).unwrap() as usize, them.len());
    assert!(pieces.len() >= 8, "{} pieces", pieces.len());
    for p in &pieces {
        let path = if p.turn.side == Side::Me { &me_path } else { &them_path };
        let start_ms = calllines::ms(p.turn.a);
        // What the player reads for the line: from its start time on.
        // Times are kept in whole milliseconds: at most 16 samples early.
        let from = (start_ms * RATE as u64 / 1000) as usize;
        assert!(from <= p.turn.a && p.turn.a - from < RATE / 1000, "{from} vs {}", p.turn.a);
        let early = p.turn.a - from;
        let saved = read_wav_range(path, from as u64, early + p.pcm.len()).unwrap();
        assert_eq!(saved.len(), early + p.pcm.len());
        let saved = &saved[early..];
        let off = saved.iter().zip(&p.pcm).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(off < 1.0 / 16_000.0, "{:?} at {start_ms} ms: the file differs by {off}", p.turn.side);
    }
    let _ = std::fs::remove_dir_all(&dir);
}
