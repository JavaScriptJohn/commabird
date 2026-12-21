//! A call cut into turns while it records, so each turn can be transcribed
//! as soon as the person stops talking and the transcript fills in live
//! (meeting.rs does the transcribing).
//!
//! Each track is fed in as it's recorded. Every so often the voice detector
//! looks at the audio since the last quiet moment that can't change any
//! more, the stretches of talking become turns exactly as after a call
//! (calllines.rs), and every turn that nobody's later talking could still
//! join is handed out with its audio. Only about a minute of audio is kept.
//!
//! Platform-free (std): engine-tests runs it.

use crate::calllines::{self, Side, Turn, RATE, TURN_QUIET};

/// A stretch of talking that ended this long before the newest audio won't
/// change any more (the detector pads and joins stretches by under a second).
const SETTLE: usize = RATE * 3 / 2;
/// A turn is done once its side has been quiet this long after it: the
/// pause that ends a turn, and a little for the detector to notice talking.
const DONE_AFTER: usize = TURN_QUIET + RATE / 2;
/// The detector never looks back further than this: talking still going on
/// after this long is settled up to its quietest moment in the last ten
/// seconds (a breath or a comma), which also ends the line there, so a long
/// answer shows in parts while it goes on.
const LONGEST_OPEN: usize = 15 * RATE;
/// How far back settled stretches stay, for joining turns and for checking
/// what the other side was doing.
const KEEP: usize = 90 * RATE;
/// A turn still going after this long is cut at its latest pause between
/// sentences, so its first part shows without waiting for the rest...
const SPLIT_AFTER: usize = 12 * RATE;
/// ...as long as that part is at least this long.
const SHORTEST_PART: usize = 4 * RATE;
/// What's left of a turn after the part handed out earlier is dropped when
/// shorter than this (the detector's edges moved a few milliseconds).
const SCRAP: usize = RATE * 3 / 10;
/// One side's recording may lag the other's by this much before the clock
/// stops waiting for it.
const MAX_LAG: usize = 5 * RATE;

/// A turn that's done, with its audio, ready to transcribe.
#[derive(Debug)]
pub struct Piece {
    pub turn: Turn,
    pub pcm: Vec<f32>,
}

struct Track {
    side: Side,
    /// The audio from sample `base` on.
    pcm: Vec<f32>,
    base: usize,
    /// Where the detector's next look starts: a quiet moment, or where
    /// long talking was settled.
    from: usize,
    /// Stretches of talking before `from`, which won't change.
    settled: Vec<(usize, usize)>,
    /// Stretches from `from` on, as of the last look.
    open: Vec<(usize, usize)>,
    /// Where long talking was settled: a turn ends there, so its line comes
    /// out without waiting for the talking to stop.
    cuts: Vec<usize>,
    /// The audio before this has been handed out.
    done: usize,
    /// Nothing before this is needed again (no turn still to come starts earlier).
    needed: usize,
}

impl Track {
    fn new(side: Side) -> Self {
        Track { side, pcm: Vec::new(), base: 0, from: 0, settled: Vec::new(), open: Vec::new(), cuts: Vec::new(), done: 0, needed: 0 }
    }

    fn len(&self) -> usize {
        self.base + self.pcm.len()
    }

    fn spans(&self) -> Vec<(usize, usize)> {
        self.settled.iter().chain(self.open.iter()).copied().collect()
    }

    /// Runs the detector on the audio since `from`. At the end of the call
    /// everything it finds is settled.
    fn look(&mut self, detect: &mut dyn FnMut(Side, &[f32]) -> Vec<(usize, usize)>, last: bool) {
        let len = self.len();
        if self.from >= len {
            self.open.clear();
            return;
        }
        let off = self.from;
        let found: Vec<(usize, usize)> = detect(self.side, &self.pcm[self.from - self.base..])
            .into_iter()
            .map(|(a, b)| (a + off, (b + off).min(len)))
            .filter(|(a, b)| b > a)
            .collect();
        if last {
            self.settled.extend(found);
            self.open.clear();
            self.from = len;
            return;
        }
        // The stretches that ended a while ago are settled; the rest stay open.
        let mut prev = self.from;
        let mut open: Vec<(usize, usize)> = Vec::new();
        for (a, b) in found {
            if open.is_empty() && b + SETTLE <= len {
                self.settled.push((a, b));
                prev = b;
            } else {
                open.push((a, b));
            }
        }
        self.from = match open.first_mut() {
            None => prev.max(len.saturating_sub(SETTLE)),
            // Talking that has gone on a long time: settle it up to its
            // quietest recent moment, so the detector's look stays short.
            Some(first) if len - first.0 > LONGEST_OPEN => {
                let hi = len - SETTLE;
                let lo = hi.saturating_sub(10 * RATE).max(first.0 + SHORTEST_PART);
                let cut = calllines::quietest(&self.pcm, lo - self.base, hi - self.base) + self.base;
                self.settled.push((first.0, cut));
                self.cuts.push(cut);
                first.0 = cut;
                cut
            }
            // Otherwise from the quiet before the talking still going on,
            // keeping up to a second of it for the detector.
            Some(first) => {
                let gap = first.0.saturating_sub(prev);
                prev + if gap > 2 * RATE { gap - RATE } else { gap / 2 }
            }
        };
        self.open = open;
    }

    /// Lets go of audio and stretches that no turn still to come needs.
    fn trim(&mut self, keep_spans_from: usize) {
        let cut = self.needed.min(self.from).min(self.len());
        if cut > self.base + 10 * RATE {
            self.pcm.drain(..cut - self.base);
            self.base = cut;
        }
        self.settled.retain(|&(_, b)| b >= keep_spans_from);
        self.cuts.retain(|&c| c >= keep_spans_from);
    }
}

/// Both sides of a call being cut into turns as it records.
pub struct Live {
    me: Track,
    them: Option<Track>,
    /// The other side has nothing still to come that starts before this
    /// sample (so a line of yours that ends before it can't be their echo
    /// waiting on their line).
    them_clear: usize,
}

impl Live {
    /// `them`: whether the computer's sound (the other side) is recorded.
    pub fn new(them: bool) -> Self {
        Live { me: Track::new(Side::Me), them: them.then(|| Track::new(Side::Them)), them_clear: if them { 0 } else { usize::MAX } }
    }

    /// Adds newly recorded audio (16 kHz mono) to each side.
    pub fn push(&mut self, me: &[f32], them: &[f32]) {
        self.me.pcm.extend_from_slice(me);
        if let Some(t) = &mut self.them {
            t.pcm.extend_from_slice(them);
        }
    }

    /// Samples recorded so far, on the mic's clock.
    pub fn recorded(&self) -> usize {
        self.me.len()
    }

    /// See [`Live::them_clear`]'s field: in samples, `usize::MAX` with no other side.
    pub fn them_clear(&self) -> usize {
        self.them_clear
    }

    /// How far both sides have been recorded (one side may lag a little).
    fn now(&self) -> usize {
        match &self.them {
            None => self.me.len(),
            Some(t) => {
                let (lo, hi) = (self.me.len().min(t.len()), self.me.len().max(t.len()));
                lo.max(hi.saturating_sub(MAX_LAG))
            }
        }
    }

    /// Looks at the new audio and hands out every turn that's done, in time
    /// order. `last`: the call has ended, so every turn left is done.
    /// `detect` finds the stretches of talking in a side's audio (sample
    /// offsets into what it's given).
    pub fn step(&mut self, detect: &mut dyn FnMut(Side, &[f32]) -> Vec<(usize, usize)>, last: bool) -> Vec<Piece> {
        self.me.look(detect, last);
        if let Some(t) = &mut self.them {
            t.look(detect, last);
        }
        let now = if last { usize::MAX } else { self.now() };
        let me_spans = self.me.spans();
        let them_spans = self.them.as_ref().map(|t| t.spans()).unwrap_or_default();
        self.me.needed = self.me.from;
        if let Some(t) = &mut self.them {
            t.needed = t.from;
        }
        let mut out: Vec<Piece> = Vec::new();
        for t in calllines::turns(&me_spans, &them_spans) {
            let track = match t.side {
                Side::Me => &mut self.me,
                Side::Them => match &mut self.them {
                    Some(x) => x,
                    None => continue,
                },
            };
            // Already handed out, or the start of it was (a turn that grew
            // back over one that was done).
            let a = t.a.max(track.done).max(track.base);
            if t.b <= a {
                continue;
            }
            let turn_done = t.b.saturating_add(DONE_AFTER) <= now;
            // A long turn still going: cut it at its latest settled pause
            // between sentences, so what was said so far shows.
            if !turn_done && t.b - a > SPLIT_AFTER {
                let own = if t.side == Side::Me { &me_spans } else { &them_spans };
                let inside: Vec<&(usize, usize)> = own.iter().filter(|s| s.1 > a && s.0 < t.b).collect();
                let pause = inside
                    .windows(2)
                    .filter(|w| w[0].1 <= track.from && w[1].0 > w[0].1)
                    .map(|w| (w[0].1 + w[1].0) / 2)
                    .filter(|&c| c >= a + SHORTEST_PART && c + SCRAP < t.b)
                    .last();
                if let Some(c) = pause {
                    track.cuts.push(c);
                }
            }
            // A turn ends where long talking was settled or cut at a pause;
            // the part after the last cut is done once its side has paused.
            let mut bounds = vec![a];
            bounds.extend(track.cuts.iter().copied().filter(|&c| c > a && c < t.b));
            bounds.push(t.b);
            'parts: for (k, w) in bounds.windows(2).enumerate() {
                let done = k + 2 < bounds.len() || turn_done;
                let pieces = calllines::cut_long(Turn { side: t.side, a: w[0] - track.base, b: w[1] - track.base }, &track.pcm);
                let n = pieces.len();
                for (i, p) in pieces.into_iter().enumerate() {
                    // The last piece of a turn still going can still grow.
                    if !done && i + 1 == n {
                        track.needed = track.needed.min(p.a + track.base);
                        break 'parts;
                    }
                    let turn = Turn { side: t.side, a: p.a + track.base, b: p.b + track.base };
                    if turn.b - turn.a >= SCRAP {
                        out.push(Piece { turn, pcm: track.pcm[p.a..p.b].to_vec() });
                    }
                    track.done = turn.b;
                }
            }
        }
        self.them_clear = match &self.them {
            None => usize::MAX,
            Some(_) if last => usize::MAX,
            Some(t) => t.needed.min(now.saturating_sub(SETTLE)),
        };
        let keep_from = self.me.needed.min(self.them.as_ref().map_or(usize::MAX, |t| t.needed)).saturating_sub(KEEP);
        self.me.trim(keep_from);
        if let Some(t) = &mut self.them {
            t.trim(keep_from);
        }
        out.sort_by_key(|p| (p.turn.a, p.turn.side == Side::Them));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: usize = RATE;

    /// A track that's loud (0.3) where `talk` says and silent elsewhere.
    fn track(len_s: usize, talk: &[(f32, f32)]) -> Vec<f32> {
        let mut v = vec![0.0f32; len_s * S];
        for &(a, b) in talk {
            for x in &mut v[(a * S as f32) as usize..(b * S as f32) as usize] {
                *x = 0.3;
            }
        }
        v
    }

    fn detect(_: Side, pcm: &[f32]) -> Vec<(usize, usize)> {
        calllines::loud_spans_over(pcm, 0.01)
    }

    /// Feeds both tracks in quarter seconds, looking every second, and
    /// returns what was handed out with when (in seconds of recording).
    fn feed(me: &[f32], them: &[f32]) -> Vec<(f32, Turn)> {
        let mut live = Live::new(true);
        let mut out = Vec::new();
        let q = S / 4;
        let mut at = 0;
        while at < me.len() {
            let end = (at + q).min(me.len());
            live.push(&me[at..end], &them[at..end]);
            at = end;
            if at % S == 0 {
                for p in live.step(&mut detect, false) {
                    assert_eq!(p.pcm.len(), p.turn.b - p.turn.a);
                    out.push((at as f32 / S as f32, p.turn));
                }
            }
        }
        for p in live.step(&mut detect, true) {
            out.push((at as f32 / S as f32, p.turn));
        }
        out
    }

    #[test]
    fn each_turn_comes_out_soon_after_it_ends() {
        let me = track(30, &[(1.0, 4.0), (12.0, 15.0)]);
        let them = track(30, &[(5.0, 10.0)]);
        let got = feed(&me, &them);
        assert_eq!(got.len(), 3, "{got:?}");
        let sides: Vec<Side> = got.iter().map(|(_, t)| t.side).collect();
        assert_eq!(sides, vec![Side::Me, Side::Them, Side::Me]);
        // Each within about three seconds of its end, well before the call ends.
        for (when, t) in &got {
            let end = t.b as f32 / S as f32;
            assert!(*when - end <= 3.5, "turn ending {end} s came out at {when} s");
        }
    }

    #[test]
    fn turns_match_the_after_the_call_cut() {
        let talk_me = [(0.5, 3.0), (3.4, 6.0), (14.0, 15.0), (30.0, 33.0)];
        let talk_them = [(7.0, 12.5), (16.0, 22.0), (22.5, 26.0)];
        let me = track(40, &talk_me);
        let them = track(40, &talk_them);
        let live: Vec<Turn> = feed(&me, &them).into_iter().map(|(_, t)| t).collect();
        let after = calllines::turns(&calllines::loud_spans_over(&me, 0.01), &calllines::loud_spans_over(&them, 0.01));
        let mut live = live;
        live.sort_by_key(|t| (t.a, t.side == Side::Them));
        // The same turns; the detector's 100 ms steps may fall differently.
        assert_eq!(live.len(), after.len(), "{live:?}\n{after:?}");
        for (l, a) in live.iter().zip(&after) {
            assert_eq!(l.side, a.side);
            assert!(l.a.abs_diff(a.a) <= S / 7 && l.b.abs_diff(a.b) <= S / 7, "{l:?} vs {a:?}");
        }
    }

    #[test]
    fn a_long_monologue_comes_out_in_pieces_while_it_goes_on() {
        // Two and a half minutes of talking with a short breath every 7 s.
        let mut talk = Vec::new();
        let mut t = 1.0;
        while t < 150.0 {
            talk.push((t, t + 6.8));
            t += 7.0;
        }
        let me = track(160, &[]);
        let them = track(160, &talk);
        let got = feed(&me, &them);
        assert!(got.len() >= 4, "{got:?}");
        // Pieces tile the talking with no overlap, none longer than a turn may run.
        for w in got.windows(2) {
            assert!(w[0].1.b <= w[1].1.a);
        }
        assert!(got.iter().all(|(_, t)| t.b - t.a <= calllines::TURN_MAX));
        // The first piece came out long before the talking stopped.
        assert!(got[0].0 < 20.0, "{got:?}");
        let covered: usize = got.iter().map(|(_, t)| t.b - t.a).sum();
        assert!(covered as f32 / S as f32 > 140.0);
    }

    #[test]
    fn a_long_turn_shows_its_sentences_so_far() {
        // 26 s of talking in sentences with 1.2 s pauses, as the voice
        // detector hears a person explaining something.
        let mut talk = Vec::new();
        let mut t = 1.0;
        while t < 27.0 {
            talk.push((t, t + 4.0));
            t += 5.2;
        }
        let me = track(40, &[]);
        let them = track(40, &talk);
        let got = feed(&me, &them);
        assert!(got.len() >= 2, "{got:?}");
        // The first part is out long before the talking stops (at about 27 s).
        assert!(got[0].0 <= 16.0, "{got:?}");
        // Cut in a pause, never inside a sentence.
        for (_, p) in &got[..got.len() - 1] {
            let end = p.b as f32 / S as f32;
            assert!(talk.iter().all(|&(a, b)| end <= a || end >= b), "cut at {end} s inside a sentence");
        }
    }

    #[test]
    fn one_long_stretch_shows_in_parts_cut_where_its_quietest() {
        // 26 s with only short dips between words (as `say` reads a long
        // paragraph): the detector hears one stretch.
        let mut them = track(40, &[(1.0, 27.0)]);
        // A breath at 13.3 s.
        for x in &mut them[13 * S + S / 4..13 * S + S * 4 / 10] {
            *x = 0.0;
        }
        let me = track(40, &[]);
        let got = feed(&me, &them);
        assert!(got.len() >= 2, "{got:?}");
        assert!(got[0].0 <= 18.0, "first part out at {} s", got[0].0);
        let cut = got[0].1.b as f32 / S as f32;
        assert!((13.25..=13.4).contains(&cut), "cut at {cut} s, not in the breath");
    }

    #[test]
    fn talking_without_a_pause_is_settled_and_memory_stays_small() {
        // Ten minutes of the other side talking without a break, then quiet.
        let me = track(620, &[]);
        let them = track(620, &[(0.0, 600.0)]);
        let mut live = Live::new(true);
        let mut pieces = Vec::new();
        for s in 0..620 {
            live.push(&me[s * S..(s + 1) * S], &them[s * S..(s + 1) * S]);
            pieces.extend(live.step(&mut detect, false));
            let t = live.them.as_ref().unwrap();
            assert!(t.pcm.len() <= 80 * S, "kept {} s at {s} s", t.pcm.len() / S);
            assert!(t.len() - t.from <= 20 * S, "looking back {} s at {s} s", (t.len() - t.from) / S);
        }
        pieces.extend(live.step(&mut detect, true));
        let total: usize = pieces.iter().map(|p| p.turn.b - p.turn.a).sum();
        assert!(total >= 599 * S && total <= 601 * S, "{}", total as f32 / S as f32);
        assert!(pieces.iter().all(|p| p.turn.b - p.turn.a <= calllines::TURN_MAX));
    }

    #[test]
    fn your_line_waits_until_theirs_at_the_same_time_is_out() {
        let me = track(20, &[(2.0, 6.0)]);
        let them = track(20, &[(2.0, 9.0)]);
        let mut live = Live::new(true);
        for s in 0..20 {
            live.push(&me[s * S..(s + 1) * S], &them[s * S..(s + 1) * S]);
            for p in live.step(&mut detect, false) {
                if p.turn.side == Side::Me {
                    // Their turn (to 9 s) isn't out yet when yours is.
                    assert!(live.them_clear() < 9 * S);
                }
            }
        }
        assert!(live.them_clear() >= 9 * S);
    }

    #[test]
    fn mic_only_has_nothing_to_wait_for() {
        let mut live = Live::new(false);
        let me = track(10, &[(1.0, 3.0)]);
        live.push(&me, &[]);
        let got = live.step(&mut detect, false);
        assert_eq!(got.len(), 1);
        assert_eq!(live.them_clear(), usize::MAX);
    }
}
