//! What a press of a single-key hotkey means. Pure rules, no keyboard hooks,
//! so they're tested on any machine (see apps/desktop/engine-tests).
//!
//! For a modifier hotkey (Cmd, Ctrl, Alt...):
//! - Idle: held past a short delay, it starts dictation (hold to talk); a
//!   quick tap starts it too. Used for a shortcut right away, it does nothing.
//! - Dictating: it stops on release, not on press, because only then is it
//!   clear it wasn't the start of a shortcut. Used for a shortcut (Cmd+C,
//!   Cmd+V...), the dictation is thrown away and nothing is sent anywhere.
//!
//! Other keys (Caps Lock, F-keys) act the moment they go down and up.

use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyEvent {
    Pressed,
    Released,
    /// Another key was pressed while the hotkey was held.
    Chord,
    /// The hotkey (a modifier) was used for a shortcut such as Cmd+C while a
    /// dictation was already running: throw the dictation away.
    Cancel,
}

/// A modifier has to be held this long before dictation starts, so quick
/// shortcuts like Alt+Tab never flash the pill. A plain tap still toggles.
pub const MODIFIER_DELAY: Duration = Duration::from_millis(130);

/// Another key this soon after the hotkey went down means a shortcut (Cmd+C),
/// so the dictation it started is thrown away. Later, the user is clearly
/// holding it to talk: a stray key must never throw their words away.
pub const CHORD_GRACE: Duration = Duration::from_millis(1500);

/// A second tap this soon after a tap started a dictation means "double-tap":
/// command mode instead of stopping. Measured from when the dictation
/// started, which for a modifier is the first tap's release.
pub const DOUBLE_TAP: Duration = Duration::from_millis(420);

/// Whether a press while dictating is the second half of a double-tap that
/// should switch to command mode, rather than a press that stops.
/// `since_start` is how long the dictation has been running; `switchable` is
/// false when command mode is off, or the dictation is already a command or
/// is going into a game's chat.
pub fn is_double_tap(since_start: Duration, switchable: bool) -> bool {
    switchable && since_start < DOUBLE_TAP
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    /// The hotkey went down; `recording` says whether a dictation is running.
    Down { recording: bool },
    Up,
    /// Another key went down.
    Other,
    /// The wait returned by `wait` ran out.
    Timeout,
}

#[derive(Clone, Copy, Debug)]
struct Down {
    at: Instant,
    /// Pressed was sent (dictation started by this press).
    sent: bool,
    /// Another key was used with it.
    chorded: bool,
    /// A dictation was already running when it went down.
    was_recording: bool,
}

#[derive(Default, Debug)]
pub struct KeyMachine {
    down: Option<Down>,
}

impl KeyMachine {
    /// How long to wait for the next event before feeding `Timeout`.
    pub fn wait(&self, now: Instant) -> Option<Duration> {
        match self.down {
            Some(d) if !d.sent && !d.chorded && !d.was_recording => Some(MODIFIER_DELAY.saturating_sub(now - d.at)),
            _ => None,
        }
    }

    pub fn feed(&mut self, input: Input, modifier: bool, now: Instant) -> Vec<KeyEvent> {
        use KeyEvent::*;
        match input {
            Input::Down { recording } => {
                if !modifier {
                    return vec![Pressed];
                }
                if self.down.is_none() {
                    self.down = Some(Down { at: now, sent: false, chorded: false, was_recording: recording });
                }
                vec![]
            }
            Input::Up => {
                if !modifier {
                    return vec![Released];
                }
                match self.down.take() {
                    Some(d) if d.sent => vec![Released],
                    // A tap (or, while dictating, any press and release that
                    // wasn't a shortcut): start or stop like any hotkey.
                    Some(d) if !d.chorded => vec![Pressed, Released],
                    _ => vec![],
                }
            }
            Input::Other => match self.down {
                Some(d) if !d.chorded => {
                    self.down = Some(Down { chorded: true, ..d });
                    if d.sent && now - d.at >= CHORD_GRACE {
                        // Talking for a while already: keep going, and let go
                        // of the key to finish as usual.
                        vec![]
                    } else if d.sent {
                        vec![Chord]
                    } else if d.was_recording {
                        vec![Cancel]
                    } else {
                        vec![]
                    }
                }
                _ => vec![],
            },
            Input::Timeout => match self.down {
                Some(d) if !d.sent && !d.chorded && !d.was_recording && now - d.at >= MODIFIER_DELAY => {
                    self.down = Some(Down { sent: true, ..d });
                    vec![Pressed]
                }
                _ => vec![],
            },
        }
    }
}

// Keep the pure mapping regression tests. The standalone program has
// no mechanism for applying a system-wide keyboard mapping.
#[cfg(test)]
pub mod mic_key {
    /// The 🎤 key: HID consumer page (0x0C), usage 0xCF "Voice Command".
    pub const MIC_KEY_SRC: u64 = 0x0C_0000_00CF;
    /// What CommaBird turns it into: keyboard page (0x07), usage 0x6D, F18.
    pub const MIC_KEY_DST: u64 = 0x07_0000_006D;

    /// Reads `hidutil property --get UserKeyMapping` output: entries like
    /// `{ HIDKeyboardModifierMappingSrc = N; HIDKeyboardModifierMappingDst = M; }`,
    /// or "(null)" when there are none. Recent macOS prints one row per keyboard
    /// and device, so the same mapping can show up many times: each pair is kept
    /// once, in the order first seen.
    pub fn parse_key_mappings(out: &str) -> Vec<(u64, u64)> {
        let field = |entry: &str, key: &str| -> Option<u64> {
            let rest = &entry[entry.find(key)? + key.len()..];
            let rest = rest.trim_start().strip_prefix(['=', ':'])?.trim_start().trim_start_matches('"');
            let end = rest.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(rest.len());
            let num = &rest[..end];
            match num.strip_prefix("0x").or_else(|| num.strip_prefix("0X")) {
                Some(hex) => u64::from_str_radix(hex, 16).ok(),
                None => num.parse().ok(),
            }
        };
        let mut pairs: Vec<(u64, u64)> = Vec::new();
        for entry in out.split('{').skip(1) {
            let entry = entry.split('}').next().unwrap_or("");
            if let (Some(src), Some(dst)) = (field(entry, "HIDKeyboardModifierMappingSrc"), field(entry, "HIDKeyboardModifierMappingDst")) {
                if !pairs.contains(&(src, dst)) {
                    pairs.push((src, dst));
                }
            }
        }
        pairs
    }

    /// The person's key mappings with the 🎤 key turned into F18 (`on`) or given
    /// back to macOS. Turning it off only removes CommaBird's own mapping, never one
    /// the person made themselves. None when nothing needs to change.
    pub fn mic_key_mappings(current: &[(u64, u64)], on: bool) -> Option<Vec<(u64, u64)>> {
        let ours = (MIC_KEY_SRC, MIC_KEY_DST);
        let has = current.contains(&ours);
        if on == has && current.iter().filter(|(s, _)| *s == MIC_KEY_SRC).count() == usize::from(has) {
            return None;
        }
        let mut next: Vec<(u64, u64)> = current.iter().copied().filter(|m| if on { m.0 != MIC_KEY_SRC } else { *m != ours }).collect();
        if on {
            next.push(ours);
        }
        (next != current).then_some(next)
    }

    /// The JSON `hidutil property --set` takes for a list of mappings.
    pub fn key_mappings_json(list: &[(u64, u64)]) -> String {
        let entries: Vec<String> = list
            .iter()
            .map(|(s, d)| format!("{{\"HIDKeyboardModifierMappingSrc\":{s},\"HIDKeyboardModifierMappingDst\":{d}}}"))
            .collect();
        format!("{{\"UserKeyMapping\":[{}]}}", entries.join(","))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use KeyEvent::*;

    fn ms(t0: Instant, n: u64) -> Instant {
        t0 + Duration::from_millis(n)
    }

    #[test]
    fn tap_toggles() {
        let t0 = Instant::now();
        let mut m = KeyMachine::default();
        assert_eq!(m.feed(Input::Down { recording: false }, true, t0), vec![]);
        assert_eq!(m.feed(Input::Up, true, ms(t0, 80)), vec![Pressed, Released]);
    }

    #[test]
    fn hold_to_talk() {
        let t0 = Instant::now();
        let mut m = KeyMachine::default();
        m.feed(Input::Down { recording: false }, true, t0);
        assert_eq!(m.feed(Input::Timeout, true, ms(t0, 130)), vec![Pressed]);
        assert_eq!(m.feed(Input::Up, true, ms(t0, 3000)), vec![Released]);
    }

    #[test]
    fn quick_shortcut_while_idle_does_nothing() {
        let t0 = Instant::now();
        let mut m = KeyMachine::default();
        m.feed(Input::Down { recording: false }, true, t0);
        assert_eq!(m.feed(Input::Other, true, ms(t0, 60)), vec![]);
        assert_eq!(m.feed(Input::Timeout, true, ms(t0, 200)), vec![]);
        assert_eq!(m.feed(Input::Up, true, ms(t0, 300)), vec![]);
    }

    #[test]
    fn slow_shortcut_while_idle_undoes_the_start() {
        let t0 = Instant::now();
        let mut m = KeyMachine::default();
        m.feed(Input::Down { recording: false }, true, t0);
        assert_eq!(m.feed(Input::Timeout, true, ms(t0, 130)), vec![Pressed]);
        assert_eq!(m.feed(Input::Other, true, ms(t0, 250)), vec![Chord]);
        assert_eq!(m.feed(Input::Up, true, ms(t0, 400)), vec![Released]);
    }

    #[test]
    fn stray_key_while_holding_to_talk_keeps_the_words() {
        // Holding the hotkey to talk for a few seconds, then another key shows
        // up (a stray press, or a keystroke from some other tool): the
        // dictation carries on and letting go finishes it.
        for at in [1500u64, 4000, 20_000] {
            let t0 = Instant::now();
            let mut m = KeyMachine::default();
            m.feed(Input::Down { recording: false }, true, t0);
            assert_eq!(m.feed(Input::Timeout, true, ms(t0, 130)), vec![Pressed]);
            assert_eq!(m.feed(Input::Other, true, ms(t0, at)), vec![], "nothing thrown away at {at} ms");
            assert_eq!(m.feed(Input::Up, true, ms(t0, at + 2000)), vec![Released]);
        }
    }

    #[test]
    fn shortcut_while_dictating_cancels_and_never_stops() {
        // Cmd+C in the middle of a dictation: thrown away, nothing sent.
        for gap in [20u64, 150, 400, 2000] {
            let t0 = Instant::now();
            let mut m = KeyMachine::default();
            assert_eq!(m.feed(Input::Down { recording: true }, true, t0), vec![]);
            assert_eq!(m.wait(t0), None, "no timer while dictating");
            assert_eq!(m.feed(Input::Timeout, true, ms(t0, gap)), vec![]);
            assert_eq!(m.feed(Input::Other, true, ms(t0, gap)), vec![Cancel]);
            assert_eq!(m.feed(Input::Other, true, ms(t0, gap + 50)), vec![], "one cancel per press");
            assert_eq!(m.feed(Input::Up, true, ms(t0, gap + 100)), vec![]);
        }
    }

    #[test]
    fn press_while_dictating_stops_on_release() {
        let t0 = Instant::now();
        let mut m = KeyMachine::default();
        m.feed(Input::Down { recording: true }, true, t0);
        assert_eq!(m.feed(Input::Timeout, true, ms(t0, 500)), vec![]);
        assert_eq!(m.feed(Input::Up, true, ms(t0, 600)), vec![Pressed, Released]);
    }

    #[test]
    fn double_tap_switches_to_command_mode_only_when_quick() {
        // A modifier double-tap: the dictation starts on the first release,
        // the second tap reaches the app on its own release about 250 ms later.
        let t0 = Instant::now();
        let mut m = KeyMachine::default();
        m.feed(Input::Down { recording: false }, true, t0);
        assert_eq!(m.feed(Input::Up, true, ms(t0, 90)), vec![Pressed, Released]);
        m.feed(Input::Down { recording: true }, true, ms(t0, 210));
        assert_eq!(m.feed(Input::Up, true, ms(t0, 300)), vec![Pressed, Released]);
        assert!(is_double_tap(Duration::from_millis(300 - 90), true));
        // Off, or already a command: a second tap stops as before.
        assert!(!is_double_tap(Duration::from_millis(210), false));
        // A tap to stop after talking for a while is never a double-tap.
        assert!(!is_double_tap(DOUBLE_TAP, true));
        assert!(!is_double_tap(Duration::from_secs(4), true));
    }

    #[test]
    fn plain_keys_act_immediately() {
        let t0 = Instant::now();
        let mut m = KeyMachine::default();
        assert_eq!(m.feed(Input::Down { recording: true }, false, t0), vec![Pressed]);
        assert_eq!(m.feed(Input::Up, false, t0), vec![Released]);
    }

    #[test]
    fn mic_key_mapping_keeps_the_persons_own() {
        use super::mic_key::*;
        // hidutil's own output format, with a Caps Lock -> Escape mapping.
        let out = "(\n        {\n        HIDKeyboardModifierMappingDst = 30064771113;\n        HIDKeyboardModifierMappingSrc = 30064771129;\n    }\n)\n";
        let mine = parse_key_mappings(out);
        assert_eq!(mine, vec![(0x700000039, 0x700000029)]);
        assert!(parse_key_mappings("(null)\n").is_empty());
        // macOS 27 prints a row per device; the same mapping appears on each.
        let rows = "RegistryID  Key  Value\n10000130c   UserKeyMapping   (null)\n\
            100001310   UserKeyMapping   ( { HIDKeyboardModifierMappingDst = 30064771113; HIDKeyboardModifierMappingSrc = 30064771129; } )\n\
            100001311   UserKeyMapping   ( { HIDKeyboardModifierMappingDst = 30064771113; HIDKeyboardModifierMappingSrc = 30064771129; } )\n";
        assert_eq!(parse_key_mappings(rows), mine);
        assert!(parse_key_mappings("RegistryID  Key  Value\n10000130c   UserKeyMapping   (null)\n7c21438e00009f   UserKeyMapping   (null)\n").is_empty());
        assert_eq!(parse_key_mappings("({HIDKeyboardModifierMappingSrc = 0xC000000CF; HIDKeyboardModifierMappingDst = 0x70000003E;})"), vec![(0xC000000CF, 0x70000003E)]);

        // On: added after the person's own.
        let on = mic_key_mappings(&mine, true).expect("changes");
        assert_eq!(on, vec![(0x700000039, 0x700000029), (MIC_KEY_SRC, MIC_KEY_DST)]);
        assert_eq!(mic_key_mappings(&on, true), None);
        // Off: only CommaBird's own mapping goes.
        assert_eq!(mic_key_mappings(&on, false), Some(mine.clone()));
        assert_eq!(mic_key_mappings(&mine, false), None);
        // Someone else's 🎤 -> F5 remap: replaced when CommaBird takes the key, left alone otherwise.
        let theirs = vec![(MIC_KEY_SRC, 0x70000003E)];
        assert_eq!(mic_key_mappings(&theirs, true), Some(vec![(MIC_KEY_SRC, MIC_KEY_DST)]));
        assert_eq!(mic_key_mappings(&theirs, false), None);

        assert_eq!(
            key_mappings_json(&[(MIC_KEY_SRC, MIC_KEY_DST)]),
            format!("{{\"UserKeyMapping\":[{{\"HIDKeyboardModifierMappingSrc\":{},\"HIDKeyboardModifierMappingDst\":{}}}]}}", 0xC000000CFu64, 0x70000006Du64)
        );
        assert_eq!(key_mappings_json(&[]), "{\"UserKeyMapping\":[]}");
    }
}
