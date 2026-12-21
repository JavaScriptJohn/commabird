//! Undo and live replacement share one guarded deletion path.

use crate::{cliptx::Receipt, destination::Destination, paste, textflow};
#[cfg(any(test, windows))]
use crate::cliptx::Dispatch;
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::{Duration, Instant};
use unicode_segmentation::UnicodeSegmentation;

struct Last {
    text: String,
    target: Destination,
    receipt: Arc<Receipt>,
    at: Instant,
}

static LAST: Mutex<Option<Last>> = Mutex::new(None);
const WINDOW: Duration = Duration::from_secs(10 * 60);
const UNDO_PHRASES: &[&str] = &["scratch that", "delete that", "undo", "undo that", "erase that", "remove that"];

/// Only successful dictation inserts in identifiable fields are candidates.
/// A pending clipboard read must still settle before undo can run.
pub fn delivered(insert: Option<&str>, target: &Destination, receipt: &Arc<Receipt>, command: bool) {
    *LAST.lock() = candidate(insert, command, target.has_field()).map(|text| Last {
        text: text.to_owned(),
        target: target.clone(),
        receipt: receipt.clone(),
        at: Instant::now(),
    });
}

fn candidate(insert: Option<&str>, command: bool, field_known: bool) -> Option<&str> {
    insert.filter(|text| !command && field_known && !text.is_empty())
}

pub fn forget() {
    *LAST.lock() = None;
}

pub fn missed(receipt: &Receipt) {
    let mut last = LAST.lock();
    if last.as_ref().is_some_and(|l| std::ptr::eq(l.receipt.as_ref(), receipt)) {
        *last = None;
    }
}

pub fn is_undo(raw: &str) -> bool {
    let said = textflow::normalize(raw);
    UNDO_PHRASES.iter().any(|p| said == *p)
}

pub fn undo(target: &Destination) -> Result<usize, String> {
    let last = LAST.lock().take().ok_or("Nothing to take back")?;
    if last.at.elapsed() > WINDOW {
        return Err("Nothing recent to take back".into());
    }
    if !last.receipt.allows_undo() || !last.target.same_field(target) {
        return Err("I couldn't confirm the last paste in this field, so I left it alone".into());
    }
    erase(target, &last.text, textflow::backspaces_for(&last.text))
}

/// Check the entire draft even when just its last few graphemes change.
pub fn erase(target: &Destination, text: &str, count: usize) -> Result<usize, String> {
    erase_verified(
        text,
        count,
        || paste::wait_for_modifiers_up(1500),
        |look| target.before_edit(look),
        |count| target.same_window() && paste::erase_batch(count),
    )
    .map_err(str::to_owned)
}

/// Prepare the clipboard before touching the draft. If the original field
/// is busy, changed or selected, we can still leave the draft intact.
#[cfg(windows)]
pub fn replace(
    target: &Destination, draft: &str, count: usize, insert: &str, restore: bool, receipt: &Arc<Receipt>,
) -> Result<(), String> {
    if !paste::wait_for_modifiers_up(1500) {
        return Err("Let go of the modifier keys, then try again".into());
    }
    let edit = || replace_verified(draft, count, |look| target.before_edit(look), |n, last| {
        paste::replace_batch(n, last, target)
    });
    paste::paste_within(insert, restore, paste::Stage::Replace(&edit), receipt, || target.can_insert(true))
}

#[cfg(any(test, windows))]
fn replace_verified(
    draft: &str, count: usize, before: impl FnMut(usize) -> Option<String>,
    mut send: impl FnMut(usize, bool) -> Dispatch,
) -> Dispatch {
    let mut left = count;
    let mut outcome = Dispatch::Skipped;
    // Modifiers were released before staging. Each batch checks them
    // again without waiting, after a fresh field and clipboard check.
    let result = erase_verified(draft, count, || true, before, |n| {
        let last = n == left;
        let sent = send(n, last);
        if sent == Dispatch::Sent && last {
            outcome = Dispatch::Sent;
        } else if sent != Dispatch::Skipped {
            // Even a successful intermediate batch has changed the draft.
            // A later failure must never allow replay.
            outcome = Dispatch::Incomplete;
        }
        left -= n;
        sent == Dispatch::Sent
    });
    if let Err(reason) = result {
        crate::diag::log(&format!("live replacement stopped: {reason}"));
    }
    outcome
}

/// The read belongs *after* the modifier wait. For long passages, stop
/// between batches if the user moved the cursor or the editor treated a
/// character differently. Never keep pressing keys on a partial failure.
fn erase_verified(
    text: &str,
    count: usize,
    released: impl FnOnce() -> bool,
    mut before: impl FnMut(usize) -> Option<String>,
    mut send: impl FnMut(usize) -> bool,
) -> Result<usize, &'static str> {
    if !released() {
        return Err("Let go of the modifier keys, then try again");
    }
    if count == 0 { return Ok(0); }
    let initial = before(text.encode_utf16().count() + 200)
        .filter(|s| textflow::exact_suffix(s, text))
        .ok_or("I couldn't verify the text at the cursor, so I left it alone")?;
    let initial = textflow::line_endings(&initial);
    let text = textflow::line_endings(text);
    let base = initial.len() - text.len();
    let starts: Vec<_> = text.grapheme_indices(true).map(|(i, _)| i).chain([text.len()]).collect();
    let mut left = starts.len() - 1;
    let keep = left.checked_sub(count).ok_or("The text changed length, so I left it alone")?;
    while left > keep {
        let previous = left;
        let batch = (left - keep).min(40);
        if !send(batch) {
            return Err("I couldn't finish removing the text");
        }
        left -= batch;
        if left == keep { break; }

        // Keystrokes can return well before the editor has applied them.
        // Accept only forward progress through this exact batch in the
        // original field. Wait for the remaining keys, never resend them.
        let deadline = Instant::now() + Duration::from_millis(400);
        let look = text[..starts[previous]].encode_utf16().count() + 200;
        let mut last_seen = previous;
        loop {
            std::thread::sleep(Duration::from_millis(15));
            let current = before(look).ok_or("I lost track of the field, so I stopped")?;
            let current = textflow::line_endings(&current);
            // Try the longest match first. With "aaaa..." a stale line can
            // also end in the shorter string we expect after all the keys.
            let visible = (left..=previous).rev().find(|&n| {
                let expected = &initial[..base + starts[n]];
                current == expected || (base > 0 && current.ends_with(expected))
            });
            let Some(n) = visible.filter(|n| *n <= last_seen) else {
                return Err("The text changed partway through, so I stopped");
            };
            if n == left {
                if !textflow::exact_suffix(&current, &text[..starts[left]]) {
                    return Err("The text changed partway through, so I stopped");
                }
                break;
            }
            if Instant::now() >= deadline {
                return Err("The editor didn't finish removing the text");
            }
            last_seen = n;
        }
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_successful_insert_into_an_identified_field_can_be_undone() {
        assert_eq!(candidate(None, false, true), None); // failed paste
        assert_eq!(candidate(Some("words"), false, false), None);
        assert_eq!(candidate(Some("rewrite"), true, true), None);
        assert_eq!(candidate(Some("words"), false, true), Some("words"));
    }

    #[test]
    fn spots_undo_phrases() {
        assert!(is_undo("Scratch that."));
        assert!(is_undo("undo"));
        assert!(!is_undo("scratch that idea about Tuesday"));
    }

    #[test]
    fn no_blind_backspaces_even_immediately_after_pasting() {
        for field in [None, Some("different text".into()), Some("hello world!".into())] {
            let result = erase_verified("hello world", 11, || true, |_| field.clone(), |_| panic!("sent a key"));
            assert!(result.is_err());
        }
        let changed = std::cell::Cell::new(false);
        let result = erase_verified("hello", 5, || { changed.set(true); true }, |_| {
            Some(if changed.get() { "other" } else { "hello" }.into())
        }, |_| panic!("trusted a stale read"));
        assert!(result.is_err());
        assert!(erase_verified("hello", 5, || false, |_| panic!("read before release"), |_| panic!("sent a key")).is_err());
    }

    #[test]
    fn counts_graphemes_and_checks_each_remaining_prefix() {
        let text = "👩🏽‍💻e\u{301}\r\n";
        let mut sent = Vec::new();
        let n = erase_verified(text, 3, || true, |_| Some(format!("my notes {text}")), |n| { sent.push(n); true });
        assert_eq!(n, Ok(3));
        assert_eq!(sent, [3]);
        let long = "💡".repeat(41);
        let mut reads = [long.clone(), "changed".to_string()].into_iter();
        let result = erase_verified(&long, 41, || true, |_| reads.next(), |n| { sent.push(n); true });
        assert!(result.is_err());
        assert_eq!(sent, [3, 40]);
    }

    #[test]
    fn correcting_the_end_still_requires_the_whole_live_draft() {
        let draft = "If it rains we can";
        let mut sent = Vec::new();
        for field in ["Different prefix we can", "If it rains we can"] {
            let result = erase_verified(draft, 7, || true, |_| Some(field.into()), |n| { sent.push(n); true });
            assert_eq!(result.is_ok(), field == draft);
        }
        assert_eq!(sent, [7]);
        assert!(erase_verified(draft, 99, || true, |_| Some(draft.into()), |_| panic!("too many keys")).is_err());
    }

    #[test]
    fn replacement_keeps_the_last_erase_and_paste_together() {
        let mut sent = Vec::new();
        let draft = "a".repeat(84);
        let mut reads = [84, 44, 4].into_iter();
        let result = replace_verified(&draft, 83, |_| reads.next().map(|n| draft[..n].into()), |n, paste| {
            sent.push((n, paste));
            Dispatch::Sent
        });
        assert_eq!(result, Dispatch::Sent);
        assert_eq!(sent, [(40, false), (40, false), (3, true)]);
        let result = replace_verified("hello", 5, |_| Some("hello".into()), |n, paste| {
            assert_eq!((n, paste), (5, true));
            Dispatch::Sent
        });
        assert_eq!(result, Dispatch::Sent);
    }

    #[test]
    fn a_stale_or_interrupted_replacement_never_sends_extra_keys() {
        for field in [None, Some("other".into())] {
            let result = replace_verified("hello", 5, |_| field.clone(), |_, _| panic!("edited a different field"));
            assert_eq!(result, Dispatch::Skipped);
        }
        for sent in [Dispatch::Skipped, Dispatch::Incomplete] {
            let mut calls = 0;
            let result = replace_verified("hello", 5, |_| Some("hello".into()), |_, _| {
                calls += 1;
                sent
            });
            assert_eq!(result, sent);
            assert_eq!(calls, 1);
        }
        let draft = "a".repeat(50);
        let mut reads = [draft.clone(), "changed".into()].into_iter();
        let result = replace_verified(&draft, 50, |_| reads.next(), |n, paste| {
            assert_eq!((n, paste), (40, false));
            Dispatch::Sent
        });
        assert_eq!(result, Dispatch::Incomplete);
    }

    #[test]
    fn wait_for_already_sent_keys_without_repeating_a_batch() {
        let draft = "a".repeat(90);
        let mut reads = [90, 90, 80, 60, 50, 32, 10].into_iter();
        let mut sent = Vec::new();
        let result = erase_verified(&draft, 83, || true, |_| {
            reads.next().map(|n| format!("Notes: {}", &draft[..n]))
        }, |n| { sent.push(n); true });
        assert_eq!(result, Ok(83));
        assert_eq!(sent, [40, 40, 3]);
        assert!(reads.next().is_none());
    }

    #[test]
    fn never_send_more_keys_if_progress_stalls_or_reverses() {
        let draft = "a".repeat(60);
        for observed in [vec![60, 60], vec![60, 32, 35, 20], vec![60, 10], vec![60]] {
            let mut reads = observed.into_iter();
            let mut sent = Vec::new();
            let result = erase_verified(&draft, 60, || true, |_| {
                reads.next().map(|n| draft[..n].to_string())
            }, |n| { sent.push(n); true });
            assert!(result.is_err());
            assert_eq!(sent, [40]);
        }
    }
}
