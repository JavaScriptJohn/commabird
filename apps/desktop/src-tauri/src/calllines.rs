//! A recorded call as lines of dialogue. Two tracks come in: the mic (You)
//! and the computer's sound (Them). Each side's stretches of talking are
//! joined into turns, each turn is transcribed on its own (so every line has
//! a time), the mic's copy of the other side is dropped (echo, when the call
//! plays on speakers), and the lines merge in time order.
//!
//! Platform-free (std + serde): engine-tests runs it.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Samples a second; both tracks are 16 kHz mono by the time they get here.
pub const RATE: usize = 16_000;

/// A turn keeps going across quiet shorter than this...
pub const TURN_QUIET: usize = 2 * RATE;
/// ...unless the other side talked at least this much in that quiet.
pub const TAKEOVER: usize = RATE * 8 / 10;
/// No turn runs longer: long monologues become several lines.
pub const TURN_MAX: usize = 40 * RATE;
/// A long turn is cut at its quietest moment in this last stretch before TURN_MAX.
const CUT_SEARCH: usize = 12 * RATE;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Me,
    Them,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Line {
    pub side: Side,
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

/// One side talking, from sample `a` to `b`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Turn {
    pub side: Side,
    pub a: usize,
    pub b: usize,
}

/// How much of the other side's talking falls between samples `from` and `to`.
fn talk_between(other: &[(usize, usize)], from: usize, to: usize) -> usize {
    other.iter().map(|&(a, b)| b.min(to).saturating_sub(a.max(from))).sum()
}

/// Whether the other side was talking for most of a stretch.
fn covered(other: &[(usize, usize)], a: usize, b: usize) -> bool {
    talk_between(other, a, b) * 2 > b - a
}

/// Pieces shorter than this aren't cut off a stretch.
const EDGE_MIN: usize = RATE * 4 / 10;

/// The mic's stretches cut wherever the other side starts or stops talking.
/// On speakers the mic hears their voice too, and the voice detector joins
/// that echo to your own reply when you answer straight away; cut apart,
/// the echo becomes a line of its own that [`drop_echo`] can take out.
fn split_at_edges(own: &[(usize, usize)], other: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let mut edges: Vec<usize> = other.iter().flat_map(|&(a, b)| [a, b]).collect();
    edges.sort_unstable();
    let mut out = Vec::new();
    for &(a, b) in own {
        let mut from = a;
        for &e in &edges {
            if e >= from + EDGE_MIN && e + EDGE_MIN <= b {
                out.push((from, e));
                from = e;
            }
        }
        if b > from {
            out.push((from, b));
        }
    }
    out
}

/// One side's stretches of talking (sorted, from the voice detector) joined
/// into turns, given the other side's. A stretch joins the turn before it
/// when the quiet between is short, the other side didn't take over in it,
/// and both were said over the other side's talking or both weren't (so an
/// echo of their words never joins your own reply).
fn side_turns(side: Side, own: &[(usize, usize)], other: &[(usize, usize)]) -> Vec<Turn> {
    let mut out: Vec<(Turn, bool)> = Vec::new();
    for &(a, b) in own {
        if b <= a {
            continue;
        }
        let over = covered(other, a, b);
        match out.last_mut() {
            Some((t, was)) if *was == over && a <= t.b + TURN_QUIET && talk_between(other, t.b, a) < TAKEOVER && b - t.a <= TURN_MAX => {
                t.b = t.b.max(b)
            }
            _ => out.push((Turn { side, a, b }, over)),
        }
    }
    out.into_iter().map(|(t, _)| t).collect()
}

/// Both sides' turns in time order. Turns longer than TURN_MAX (one long
/// stretch of talking) are cut later, where the audio is at hand
/// ([`cut_long`]).
pub fn turns(me: &[(usize, usize)], them: &[(usize, usize)]) -> Vec<Turn> {
    let mut all = side_turns(Side::Me, &split_at_edges(me, them), them);
    all.extend(side_turns(Side::Them, them, me));
    all.sort_by_key(|t| (t.a, t.side == Side::Them));
    all
}

/// Cuts a turn longer than TURN_MAX into pieces, each at the quietest 100 ms
/// in the last CUT_SEARCH before the limit, so words aren't split in half.
pub fn cut_long(t: Turn, pcm: &[f32]) -> Vec<Turn> {
    let mut out = Vec::new();
    let mut a = t.a;
    let b = t.b.min(pcm.len());
    while b - a > TURN_MAX {
        let cut = quietest(pcm, a + TURN_MAX - CUT_SEARCH, a + TURN_MAX);
        out.push(Turn { side: t.side, a, b: cut });
        a = cut;
    }
    if b > a {
        out.push(Turn { side: t.side, a, b });
    }
    out
}

/// The middle of the quietest 100 ms between samples `lo` and `hi`, where
/// a cut splits no word in half (`hi` when there's no room to look).
pub fn quietest(pcm: &[f32], lo: usize, hi: usize) -> usize {
    let frame = RATE / 10;
    let hi = hi.min(pcm.len());
    let mut best = (f32::MAX, hi);
    let mut at = lo;
    while at + frame <= hi {
        let e: f32 = pcm[at..at + frame].iter().map(|v| v * v).sum();
        if e < best.0 {
            best = (e, at + frame / 2);
        }
        at += frame / 2;
    }
    best.1
}

/// Stretches of talking found by loudness alone, for when the voice detector
/// isn't available: 100 ms windows above the track's own background level,
/// joined across gaps under half a second, widened by 0.2 s, and dropped
/// when shorter than 0.3 s (a click or a cough).
pub fn loud_spans(pcm: &[f32]) -> Vec<(usize, usize)> {
    loud_spans_over(pcm, crate::dsp::voice_threshold(crate::dsp::noise_floor(pcm, RATE as u32)))
}

/// [`loud_spans`] with the level that counts as talking given.
pub fn loud_spans_over(pcm: &[f32], thr: f32) -> Vec<(usize, usize)> {
    let win = RATE / 10;
    let mut raw: Vec<(usize, usize)> = Vec::new();
    for (i, c) in pcm.chunks(win).enumerate() {
        let level = (c.iter().map(|v| v * v).sum::<f32>() / c.len().max(1) as f32).sqrt();
        if level <= thr {
            continue;
        }
        let (a, b) = (i * win, i * win + c.len());
        match raw.last_mut() {
            Some(last) if a <= last.1 + RATE / 2 => last.1 = b,
            _ => raw.push((a, b)),
        }
    }
    raw.into_iter()
        .filter(|(a, b)| b - a >= RATE * 3 / 10)
        .map(|(a, b)| (a.saturating_sub(RATE / 5), (b + RATE / 5).min(pcm.len())))
        .collect()
}

pub fn ms(samples: usize) -> u64 {
    samples as u64 * 1000 / RATE as u64
}

/// Words for comparing lines: lower case, letters and digits only.
fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '\''))
        .map(|w| w.trim_matches('\'').to_lowercase())
        .filter(|w| !w.is_empty())
        .collect()
}

/// Lines from the other side heard this close to a mic line count as its source.
const ECHO_WINDOW_MS: u64 = 1500;

/// Drops the mic's lines that are the other side's voice coming out of the
/// speakers: most of their words are in a line of theirs said at the same
/// time. Short lines need nearly all their words matched, and one or two
/// words only go when they sit inside the other side's line in time, so a
/// quick "yes" or "okay" of your own stays. Returns the lines kept and how
/// many were dropped. (The same idea as Yogurt's echo check, MIT.)
pub fn drop_echo(lines: Vec<Line>) -> (Vec<Line>, usize) {
    let theirs: Vec<&Line> = lines.iter().filter(|l| l.side == Side::Them).collect();
    let mut drop = vec![false; lines.len()];
    for (i, l) in lines.iter().enumerate() {
        if l.side != Side::Me {
            continue;
        }
        let near: Vec<&&Line> = theirs
            .iter()
            .filter(|t| t.start_ms <= l.end_ms + ECHO_WINDOW_MS && l.start_ms <= t.end_ms + ECHO_WINDOW_MS)
            .collect();
        if near.is_empty() {
            continue;
        }
        let mine = words(&l.text);
        if mine.is_empty() {
            continue;
        }
        let heard: HashSet<String> = near.iter().flat_map(|t| words(&t.text)).collect();
        let found = mine.iter().filter(|w| heard.contains(*w)).count();
        let share = found as f32 / mine.len() as f32;
        // How much of the mic line's time the other side was talking.
        let span = (l.end_ms - l.start_ms).max(1);
        let covered: u64 = near.iter().map(|t| l.end_ms.min(t.end_ms).saturating_sub(l.start_ms.max(t.start_ms))).sum();
        let mostly_theirs = covered * 10 >= span * 8;
        let echo = match mine.len() {
            n if n >= 8 => share >= if mostly_theirs { 0.45 } else { 0.6 },
            6 | 7 => share >= if mostly_theirs { 0.6 } else { 0.8 },
            3..=5 => share >= if mostly_theirs { 0.8 } else { 0.95 },
            _ => found == mine.len() && near.iter().any(|t| t.start_ms <= l.start_ms + 300 && l.end_ms <= t.end_ms + 300),
        };
        drop[i] = echo;
    }
    let dropped = drop.iter().filter(|d| **d).count();
    let kept = lines.into_iter().zip(drop).filter(|(_, d)| !d).map(|(l, _)| l).collect();
    (kept, dropped)
}

/// A line starts with a capital, as a sentence does: a turn cut at a pause
/// mid-sentence comes back starting lower case ("then pricing"). A first
/// word written with capitals inside ("iPhone", "eBay") is left as it is.
pub fn capitalized(text: &str) -> String {
    let text = text.trim();
    let first_word = text.split_whitespace().next().unwrap_or("");
    let mut chars = first_word.chars();
    match chars.next() {
        Some(c) if c.is_lowercase() && !chars.any(char::is_uppercase) => {
            let mut out: String = c.to_uppercase().collect();
            out.push_str(&text[c.len_utf8()..]);
            out
        }
        _ => text.to_string(),
    }
}

/// Lines in time order, with lines that came back empty taken out.
pub fn in_order(mut lines: Vec<Line>) -> Vec<Line> {
    lines.retain(|l| !l.text.trim().is_empty());
    lines.sort_by_key(|l| (l.start_ms, l.side == Side::Them));
    lines
}

/// Whether the call has an other side worth labelling (a recording of a
/// room on one mic has only You lines, which would mislabel the room).
pub fn two_sided(lines: &[Line]) -> bool {
    lines.iter().any(|l| l.side == Side::Them)
}

pub fn label(side: Side, them: &str) -> String {
    match side {
        Side::Me => "You".into(),
        Side::Them if them.trim().is_empty() => "Them".into(),
        Side::Them => them.trim().into(),
    }
}

/// `m:ss`, or `h:mm:ss` past an hour.
pub fn clock(ms: u64) -> String {
    let s = ms / 1000;
    let (h, m, s) = (s / 3600, (s % 3600) / 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// The plain text of a call: a paragraph per line, each led by who spoke
/// (what summaries, copying and search read). One-sided recordings are
/// paragraphs with no labels.
pub fn text(lines: &[Line], them: &str) -> String {
    let labelled = two_sided(lines);
    let mut out: Vec<String> = Vec::new();
    let mut last: Option<Side> = None;
    for l in lines {
        let t = l.text.trim();
        if labelled && last == Some(l.side) {
            // The same person carrying on: one paragraph.
            if let Some(p) = out.last_mut() {
                p.push(' ');
                p.push_str(t);
                continue;
            }
        }
        out.push(if labelled { format!("{}: {t}", label(l.side, them)) } else { t.to_string() });
        last = Some(l.side);
    }
    out.join("\n\n")
}

/// The call as Markdown, for saving: who spoke, when, and what they said.
pub fn markdown(title: &str, lines: &[Line], them: &str, summary: Option<&str>) -> String {
    let mut out = format!("# {}\n\n", title.trim());
    if let Some(s) = summary.filter(|s| !s.trim().is_empty()) {
        out.push_str("## Summary\n\n");
        out.push_str(s.trim());
        out.push_str("\n\n## Transcript\n\n");
    }
    let labelled = two_sided(lines);
    for l in lines {
        if labelled {
            out.push_str(&format!("**{}** ({}): {}\n\n", label(l.side, them), clock(l.start_ms), l.text.trim()));
        } else {
            out.push_str(&format!("({}) {}\n\n", clock(l.start_ms), l.text.trim()));
        }
    }
    out.trim_end().to_string() + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: usize = RATE;

    fn line(side: Side, a: u64, b: u64, text: &str) -> Line {
        Line { side, start_ms: a, end_ms: b, text: text.into() }
    }

    #[test]
    fn a_conversation_becomes_alternating_turns() {
        // You talk 0-4 s and 4.5-6 s, they answer 7-12 s, you reply 13-15 s.
        let me = [(0, 4 * S), (9 * S / 2, 6 * S), (13 * S, 15 * S)];
        let them = [(7 * S, 12 * S)];
        let t = turns(&me, &them);
        assert_eq!(
            t,
            vec![
                Turn { side: Side::Me, a: 0, b: 6 * S },
                Turn { side: Side::Them, a: 7 * S, b: 12 * S },
                Turn { side: Side::Me, a: 13 * S, b: 15 * S },
            ]
        );
    }

    #[test]
    fn a_short_pause_with_their_reply_in_it_still_splits() {
        // They say "right" (1 s) in your 1.5 s pause: two turns of yours.
        let me = [(0, 4 * S), (11 * S / 2, 8 * S)];
        let them = [(4 * S + S / 4, 5 * S + S / 4)];
        let t = turns(&me, &them);
        assert_eq!(t.iter().filter(|t| t.side == Side::Me).count(), 2);
    }

    #[test]
    fn echo_on_the_mic_doesnt_split_their_turn() {
        // Their 10 s turn with a pause; the mic hears it a moment later.
        let them = [(0, 4 * S), (5 * S, 10 * S)];
        let me = [(S / 10, 4 * S + S / 3), (5 * S + S / 10, 10 * S + S / 3)];
        let t = turns(&me, &them);
        assert_eq!(t.iter().filter(|t| t.side == Side::Them).count(), 1);
    }

    #[test]
    fn echo_followed_by_your_reply_becomes_two_lines() {
        // They talk 0-5 s; the mic hears it and, without a break the voice
        // detector notices, you answer 5.3-9 s.
        let them = [(0, 5 * S)];
        let me = [(S / 20, 9 * S)];
        let t = turns(&me, &them);
        let mine: Vec<&Turn> = t.iter().filter(|t| t.side == Side::Me).collect();
        assert_eq!(mine.len(), 2, "{t:?}");
        assert_eq!(mine[0].b, 5 * S);
        assert_eq!(mine[1].a, 5 * S);
    }

    #[test]
    fn long_talk_is_cut_at_a_quiet_moment() {
        let mut pcm = vec![0.3f32; 100 * S];
        // A quiet half second at 33 s.
        for v in &mut pcm[33 * S..33 * S + S / 2] {
            *v = 0.0;
        }
        let parts = cut_long(Turn { side: Side::Me, a: 0, b: 100 * S }, &pcm);
        assert!(parts.len() >= 3);
        assert!(parts[0].b >= 33 * S && parts[0].b <= 33 * S + S / 2, "{}", parts[0].b);
        assert!(parts.iter().all(|p| p.b - p.a <= TURN_MAX));
        assert_eq!(parts.last().unwrap().b, 100 * S);
        for w in parts.windows(2) {
            assert_eq!(w[0].b, w[1].a);
        }
    }

    #[test]
    fn the_mics_copy_of_their_words_is_dropped() {
        let lines = vec![
            line(Side::Them, 1000, 6000, "So the launch moves to Thursday because legal needs another day."),
            line(Side::Me, 1200, 6300, "so the launch moves to thursday because legal needs another"),
            line(Side::Me, 7000, 9000, "Thursday works for me, I'll tell the team."),
        ];
        let (kept, dropped) = drop_echo(lines);
        assert_eq!(dropped, 1);
        assert_eq!(kept.len(), 2);
        assert!(kept.iter().any(|l| l.text.starts_with("Thursday works")));
    }

    #[test]
    fn your_own_short_reply_stays() {
        let lines = vec![
            line(Side::Them, 0, 4000, "Does that work for you? Okay, great."),
            line(Side::Me, 4200, 4700, "Okay."),
            line(Side::Me, 5000, 7000, "Yes that works for me"),
        ];
        let (kept, dropped) = drop_echo(lines);
        assert_eq!(dropped, 0);
        assert_eq!(kept.len(), 3);
    }

    #[test]
    fn talking_over_each_other_keeps_both() {
        let lines = vec![
            line(Side::Them, 0, 5000, "We should ship the update on Monday morning."),
            line(Side::Me, 1000, 4000, "I think Friday is better for the testers."),
        ];
        let (_, dropped) = drop_echo(lines);
        assert_eq!(dropped, 0);
    }

    #[test]
    fn text_and_markdown_label_each_side() {
        let lines = in_order(vec![
            line(Side::Them, 3000, 5000, "Sounds good."),
            line(Side::Me, 0, 2000, "Can we move it to Friday?"),
            line(Side::Me, 6000, 7000, "Great."),
            line(Side::Me, 7100, 8000, "Thanks."),
            line(Side::Them, 9000, 9500, "  "),
        ]);
        assert_eq!(text(&lines, "Nick"), "You: Can we move it to Friday?\n\nNick: Sounds good.\n\nYou: Great. Thanks.");
        let md = markdown("Call with Nick", &lines, "", None);
        assert!(md.starts_with("# Call with Nick\n\n**You** (0:00): Can we move it to Friday?"));
        assert!(md.contains("**Them** (0:03): Sounds good."));
    }

    #[test]
    fn a_room_on_one_mic_has_no_labels() {
        let lines = vec![line(Side::Me, 0, 2000, "First point."), line(Side::Me, 3000, 4000, "Second point.")];
        assert_eq!(text(&lines, ""), "First point.\n\nSecond point.");
    }

    #[test]
    fn clock_reads_like_a_player() {
        assert_eq!(clock(65_000), "1:05");
        assert_eq!(clock(3_725_000), "1:02:05");
    }

    #[test]
    fn a_line_cut_mid_sentence_starts_with_a_capital() {
        assert_eq!(capitalized(" then pricing, which we said was nine dollars."), "Then pricing, which we said was nine dollars.");
        assert_eq!(capitalized("Already fine."), "Already fine.");
        assert_eq!(capitalized("iPhone sales are up."), "iPhone sales are up.");
        assert_eq!(capitalized("écoute, oui."), "Écoute, oui.");
        assert_eq!(capitalized("...and then"), "...and then");
        assert_eq!(capitalized(""), "");
    }
}
