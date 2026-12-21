//! Keeping within a provider's request limits, and reading its "slow down"
//! answers.
//!
//! Groq allows 20 speech requests a minute per key (console.groq.com/docs/
//! rate-limits, December 2026), bills every request as at least 10 seconds
//! of audio, and allows 7,200 billed seconds an hour. Long dictations are
//! sent in pieces cut at pauses, every few seconds with live typing, so a
//! minute or two of talking used to run into the per-minute limit: a piece
//! was refused, and the whole dictation failed with "rate limit hit".
//!
//! So for providers with known limits, CommaBird paces its own requests: pieces
//! are spaced and capped below the limit (they just get longer when there's
//! no room), the live preview only runs with plenty of room, and every
//! request waits for a free slot. When the provider still says 429, its
//! `retry-after` (or Groq's "Please try again in 1m2.5s") says how long to
//! wait: short waits are waited out, long ones (an hourly or daily allowance
//! used up) fail fast with a message that says which limit and for how long.
//!
//! Platform-free (std only): engine-tests runs it.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// What a request is for: speech to text or a chat model (cleanup, commands).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Speech,
    Chat,
}

/// What a provider allows one key, as far as CommaBird knows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    /// Requests a minute.
    pub per_minute: u32,
    /// Billed audio seconds an hour (0: not limited, or not audio).
    pub audio_per_hour: u32,
    /// The shortest audio a request is billed as, in seconds.
    pub min_billed_s: f32,
}

/// Known limits. Groq's are the same on its free and base paid tiers; a
/// higher tier is learned from the first 429 that names its limit.
pub fn limits_for(provider: &str, kind: Kind) -> Option<Limits> {
    match (provider, kind) {
        ("groq", Kind::Speech) => Some(Limits { per_minute: 20, audio_per_hour: 7_200, min_billed_s: 10.0 }),
        ("groq", Kind::Chat) => Some(Limits { per_minute: 30, audio_per_hour: 0, min_billed_s: 0.0 }),
        _ => None,
    }
}

/// Which of a provider's limits a 429 was about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limit {
    RequestsPerMinute,
    RequestsPerDay,
    TokensPerMinute,
    TokensPerDay,
    AudioPerHour,
    AudioPerDay,
    /// Out of credit or quota (OpenAI's insufficient_quota): waiting won't help.
    Quota,
    Unknown,
}

/// Requests sent in the last hour, and what the provider last said.
#[derive(Clone, Debug, Default)]
pub struct Window {
    /// When each request went out (ms) and the audio seconds it's billed as.
    sent: VecDeque<(u64, f32)>,
    /// When the last piece of a dictation went out (ms), for spacing.
    last_piece: Option<u64>,
    /// The provider said to wait until then (ms), because of `blocked_by`.
    blocked_until: u64,
    blocked_by: Option<Limit>,
    /// A per-minute limit the provider named, when it differs from ours.
    learned_per_minute: Option<u32>,
}

const MINUTE: u64 = 60_000;
const HOUR: u64 = 3_600_000;
/// A refusal longer than this is an allowance used up, not a busy minute:
/// pieces stop waiting for it (they fail fast, to the offline engine).
const LONG_BLOCK: u64 = 20_000;

impl Window {
    fn prune(&mut self, now: u64) {
        while self.sent.front().is_some_and(|(t, _)| now.saturating_sub(*t) >= HOUR) {
            self.sent.pop_front();
        }
    }

    fn per_minute(&self, limits: Limits) -> u32 {
        self.learned_per_minute.unwrap_or(limits.per_minute).max(1)
    }

    /// Requests that went out in the last minute.
    pub fn in_last_minute(&self, now: u64) -> u32 {
        self.sent.iter().filter(|(t, _)| now.saturating_sub(*t) < MINUTE).count() as u32
    }

    /// Audio seconds billed in the last hour.
    pub fn billed_last_hour(&self, now: u64) -> f32 {
        self.sent.iter().filter(|(t, _)| now.saturating_sub(*t) < HOUR).map(|(_, s)| s).sum()
    }

    /// How long (ms) until one more request fits: 0 means now.
    pub fn wait_ms(&self, now: u64, limits: Limits) -> u64 {
        let mut wait = self.blocked_until.saturating_sub(now);
        let cap = self.per_minute(limits) as usize;
        let recent: Vec<u64> = self.sent.iter().map(|(t, _)| *t).filter(|t| now.saturating_sub(*t) < MINUTE).collect();
        if recent.len() >= cap {
            // The request that has to leave the minute before another fits.
            let leaves = recent[recent.len() - cap] + MINUTE;
            wait = wait.max(leaves.saturating_sub(now));
        }
        wait
    }

    /// Notes a request going out with this much audio (0 for chat).
    pub fn record(&mut self, now: u64, audio_s: f32, limits: Limits) {
        self.prune(now);
        let billed = if audio_s > 0.0 { audio_s.max(limits.min_billed_s) } else { 0.0 };
        self.sent.push_back((now, billed));
    }

    /// The provider said 429: nothing goes out for `wait_ms`. A per-minute
    /// limit it names (Groq: "Limit 20, Used 20") replaces ours.
    pub fn refused(&mut self, now: u64, wait_ms: u64, limit: Limit, named_limit: Option<u32>) {
        self.blocked_until = self.blocked_until.max(now + wait_ms);
        self.blocked_by = Some(limit);
        if limit == Limit::RequestsPerMinute {
            if let Some(n) = named_limit.filter(|n| *n > 0) {
                self.learned_per_minute = Some(n);
            }
        }
    }

    /// The limit the provider is holding us to right now, and for how long (ms).
    pub fn blocked(&self, now: u64) -> Option<(Limit, u64)> {
        let left = self.blocked_until.saturating_sub(now);
        (left > 0).then(|| (self.blocked_by.unwrap_or(Limit::Unknown), left))
    }

    /// Whether a dictation may send another piece now. Pieces keep to 3/5
    /// of the per-minute limit and are spaced evenly within it, leaving room
    /// for the dictation's last piece, a whole-recording retry and the next
    /// dictation. When the hour's audio is half used, a piece must be at
    /// least as long as it's billed. Otherwise the piece just grows.
    pub fn piece_ok(&self, now: u64, limits: Limits, piece_s: f32) -> bool {
        let held = self.blocked_until.saturating_sub(now);
        if held > 0 && held <= LONG_BLOCK {
            return false;
        }
        let soft = (self.per_minute(limits) * 3 / 5).max(1);
        if self.in_last_minute(now) >= soft {
            return false;
        }
        if let Some(last) = self.last_piece {
            if now.saturating_sub(last) < MINUTE / soft as u64 {
                return false;
            }
        }
        if limits.audio_per_hour > 0
            && self.billed_last_hour(now) > limits.audio_per_hour as f32 / 2.0
            && piece_s < limits.min_billed_s
        {
            return false;
        }
        true
    }

    /// Notes that a dictation sent a piece (the request itself is recorded
    /// when it goes out).
    pub fn piece_sent(&mut self, now: u64) {
        self.last_piece = Some(now);
    }

    /// Whether the live preview (optional) may use a request: only with
    /// half the minute's allowance free, so it never crowds out the pieces.
    pub fn preview_ok(&self, now: u64, limits: Limits) -> bool {
        self.blocked_until <= now && self.in_last_minute(now) < (self.per_minute(limits) / 2).max(1)
    }
}

// ---- what the provider said ---------------------------------------------------

/// How long a provider asked us to wait. The body is the most precise
/// (Groq and OpenAI: "Please try again in 7.66s", "in 1m2.5s"; Gemini:
/// "Please retry in 17.5s"); else the `retry-after` header, in seconds.
pub fn wait_from(retry_after: Option<&str>, body: &str) -> Option<Duration> {
    let lower = body.to_ascii_lowercase();
    for phrase in ["try again in ", "retry in "] {
        if let Some(i) = lower.find(phrase) {
            if let Some(d) = parse_duration(&lower[i + phrase.len()..]) {
                return Some(d);
            }
        }
    }
    let secs: f64 = retry_after?.trim().parse().ok()?;
    (secs.is_finite() && secs >= 0.0).then(|| Duration::from_millis((secs * 1000.0).round() as u64))
}

/// Reads "1h2m3.5s", "23m12s", "7.66s" or "460ms" from the start of `s`.
fn parse_duration(s: &str) -> Option<Duration> {
    let mut total = 0f64;
    let mut found = false;
    let mut rest = s.trim_start();
    loop {
        let num_len = rest.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(rest.len());
        if num_len == 0 {
            break;
        }
        let Ok(n) = rest[..num_len].parse::<f64>() else { break };
        let after = &rest[num_len..];
        let (unit_ms, unit_len) = if after.starts_with("ms") {
            (1.0, 2)
        } else if after.starts_with('h') {
            (3_600_000.0, 1)
        } else if after.starts_with('m') {
            (60_000.0, 1)
        } else if after.starts_with('s') {
            (1_000.0, 1)
        } else {
            break;
        };
        total += n * unit_ms;
        found = true;
        rest = &after[unit_len..];
    }
    found.then(|| Duration::from_millis(total.round() as u64))
}

/// Which limit a 429 names. Groq: "on requests per minute (RPM): Limit 20".
pub fn limit_from(body: &str) -> Limit {
    let b = body.to_ascii_lowercase();
    let has = |short: &str, long: &str| b.contains(short) || b.contains(long);
    if b.contains("insufficient_quota") || b.contains("check your plan and billing") {
        Limit::Quota
    } else if has("(rpm)", "requests per minute") {
        Limit::RequestsPerMinute
    } else if has("(rpd)", "requests per day") {
        Limit::RequestsPerDay
    } else if has("(tpm)", "tokens per minute") {
        Limit::TokensPerMinute
    } else if has("(tpd)", "tokens per day") {
        Limit::TokensPerDay
    } else if has("(ash)", "audio seconds per hour") {
        Limit::AudioPerHour
    } else if has("(asd)", "audio seconds per day") {
        Limit::AudioPerDay
    } else if has("per day", "perday") {
        // Gemini: "GenerateRequestsPerDayPerProjectPerModel-FreeTier".
        Limit::RequestsPerDay
    } else {
        Limit::Unknown
    }
}

/// The limit's size, when named: "Limit 20, Used 20" gives 20.
pub fn named_limit(body: &str) -> Option<u32> {
    let i = body.find("Limit ")?;
    let digits: String = body[i + 6..].chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

/// A wait in words: "a few seconds", "about 40 seconds", "about 12 minutes",
/// "about 3 hours".
pub fn in_words(wait: Duration) -> String {
    let s = wait.as_secs_f64().ceil() as u64;
    if s <= 10 {
        "a few seconds".into()
    } else if s < 90 {
        format!("about {} seconds", s.div_ceil(5) * 5)
    } else if s < 90 * 60 {
        format!("about {} minutes", s.div_ceil(60))
    } else {
        format!("about {} hours", s.div_ceil(3600))
    }
}

/// What to tell the person when a provider still refuses after CommaBird waited
/// what it could.
pub fn message(name: &str, limit: Limit, wait: Option<Duration>) -> String {
    let when = wait.map(in_words);
    match limit {
        Limit::AudioPerHour => format!(
            "You've used {name}'s hourly audio allowance for your key. It frees up in {}. Until then, pick Offline in Voice & AI.",
            when.unwrap_or_else(|| "under an hour".into())
        ),
        Limit::Quota => format!("{name} says your key is out of credit. Check your plan and billing with {name}."),
        Limit::AudioPerDay | Limit::RequestsPerDay | Limit::TokensPerDay => format!(
            "You've reached {name}'s daily limit for your key. It resets in {}. Until then, pick Offline in Voice & AI.",
            when.unwrap_or_else(|| "a few hours".into())
        ),
        _ => match wait {
            Some(w) if w > Duration::from_secs(30) => {
                format!("{name} is limiting requests from your key. Try again in {}.", in_words(w))
            }
            _ => format!("{name} is limiting requests from your key. Wait a few seconds and try again."),
        },
    }
}

// ---- this app's requests ----------------------------------------------------------

fn clock() -> &'static Instant {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now)
}

/// Milliseconds since CommaBird started (only differences matter).
pub fn now_ms() -> u64 {
    clock().elapsed().as_millis() as u64
}

fn windows() -> &'static Mutex<HashMap<String, Window>> {
    static W: OnceLock<Mutex<HashMap<String, Window>>> = OnceLock::new();
    W.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Limits are per model at Groq.
fn key(provider: &str, model: &str) -> String {
    format!("{provider}:{model}")
}

fn with<T>(provider: &str, model: &str, f: impl FnOnce(&mut Window) -> T) -> T {
    let mut all = windows().lock().unwrap_or_else(|e| e.into_inner());
    f(all.entry(key(provider, model)).or_default())
}

/// How long (ms) before a request may go out; when 0, it's counted as sent.
/// Providers without known limits only wait out what a 429 asked for.
pub fn take(provider: &str, model: &str, kind: Kind, audio_s: f32) -> u64 {
    let limits = limits_for(provider, kind);
    let now = now_ms();
    with(provider, model, |w| match limits {
        Some(limits) => {
            let wait = w.wait_ms(now, limits);
            if wait == 0 {
                w.record(now, audio_s, limits);
            }
            wait
        }
        None => w.blocked_until.saturating_sub(now),
    })
}

/// Counts a request that goes out without waiting for a slot.
pub fn count(provider: &str, model: &str, kind: Kind, audio_s: f32) {
    if let Some(limits) = limits_for(provider, kind) {
        let now = now_ms();
        with(provider, model, |w| w.record(now, audio_s, limits));
    }
}

/// The provider answered 429 with this wait.
pub fn refused(provider: &str, model: &str, wait: Duration, limit: Limit, named: Option<u32>) {
    let now = now_ms();
    with(provider, model, |w| w.refused(now, wait.as_millis() as u64, limit, named));
}

/// What the provider is holding this model to right now, if anything.
pub fn blocked(provider: &str, model: &str) -> Option<(Limit, Duration)> {
    let now = now_ms();
    with(provider, model, |w| w.blocked(now)).map(|(l, ms)| (l, Duration::from_millis(ms)))
}

/// Whether a dictation may send a `piece_s` second piece to this speech
/// model now; providers without known limits always may.
pub fn piece_ok(provider: &str, model: &str, piece_s: f32) -> bool {
    let Some(limits) = limits_for(provider, Kind::Speech) else { return true };
    let now = now_ms();
    with(provider, model, |w| w.piece_ok(now, limits, piece_s))
}

pub fn piece_sent(provider: &str, model: &str) {
    if limits_for(provider, Kind::Speech).is_some() {
        let now = now_ms();
        with(provider, model, |w| w.piece_sent(now));
    }
}

/// Whether the live preview may use a request to this speech model now.
pub fn preview_ok(provider: &str, model: &str) -> bool {
    let Some(limits) = limits_for(provider, Kind::Speech) else { return true };
    let now = now_ms();
    with(provider, model, |w| w.preview_ok(now, limits))
}

#[cfg(test)]
mod tests {
    use super::*;

    const GROQ: Limits = Limits { per_minute: 20, audio_per_hour: 7_200, min_billed_s: 10.0 };

    #[test]
    fn reads_groq_waits() {
        let body = r#"{"error":{"message":"Rate limit reached for model `whisper-large-v3-turbo` in organization `org_x` service tier `on_demand` on requests per minute (RPM): Limit 20, Used 20, Requested 1. Please try again in 2.85s. Need more tokens? Upgrade to Dev Tier today at https://console.groq.com/settings/billing","type":"requests","code":"rate_limit_exceeded"}}"#;
        assert_eq!(wait_from(Some("3"), body), Some(Duration::from_millis(2850)));
        assert_eq!(limit_from(body), Limit::RequestsPerMinute);
        assert_eq!(named_limit(body), Some(20));
        let ash = "on audio seconds per hour (ASH): Limit 7200, Used 7195, Requested 10. Please try again in 12m3.5s.";
        assert_eq!(wait_from(None, ash), Some(Duration::from_millis(723_500)));
        assert_eq!(limit_from(ash), Limit::AudioPerHour);
        assert_eq!(wait_from(None, "Please try again in 1h2m0s."), Some(Duration::from_secs(3720)));
        assert_eq!(wait_from(None, "please try again in 460ms"), Some(Duration::from_millis(460)));
        assert_eq!(wait_from(Some("7"), "{}"), Some(Duration::from_secs(7)));
        assert_eq!(wait_from(None, "{}"), None);
        assert_eq!(wait_from(Some("soon"), "try again in a bit"), None);
        // OpenAI and Gemini say it their own ways.
        let openai = "Rate limit reached for whisper-1 in organization org-x on requests per min (RPM): Limit 3, Used 3, Requested 1. Please try again in 20s.";
        assert_eq!(wait_from(None, openai), Some(Duration::from_secs(20)));
        assert_eq!(limit_from(openai), Limit::RequestsPerMinute);
        let billing = r#"{"error":{"message":"You exceeded your current quota, please check your plan and billing details.","type":"insufficient_quota"}}"#;
        assert_eq!(limit_from(billing), Limit::Quota);
        let gemini = "Quota exceeded for metric: generativelanguage.googleapis.com/generate_content_free_tier_requests, quotaId: GenerateRequestsPerDayPerProjectPerModel-FreeTier. Please retry in 17.5s.";
        assert_eq!(wait_from(None, gemini), Some(Duration::from_millis(17_500)));
        assert_eq!(limit_from(gemini), Limit::RequestsPerDay);
    }

    #[test]
    fn waits_for_a_free_slot() {
        let mut w = Window::default();
        for i in 0..20 {
            assert_eq!(w.wait_ms(i * 1000, GROQ), 0);
            w.record(i * 1000, 3.0, GROQ);
        }
        // The 21st waits for the first to leave the minute.
        assert_eq!(w.wait_ms(20_000, GROQ), 40_000);
        assert_eq!(w.wait_ms(60_000, GROQ), 0);
        // Short pieces are billed as 10 seconds.
        assert_eq!(w.billed_last_hour(60_000), 200.0);
    }

    #[test]
    fn honours_and_learns_from_refusals() {
        let mut w = Window::default();
        w.refused(1_000, 5_000, Limit::RequestsPerMinute, Some(40));
        assert_eq!(w.wait_ms(2_000, GROQ), 4_000);
        assert_eq!(w.blocked(2_000), Some((Limit::RequestsPerMinute, 4_000)));
        assert!(!w.piece_ok(2_000, GROQ, 5.0));
        assert!(!w.preview_ok(2_000, GROQ));
        assert_eq!(w.blocked(6_000), None);
        // An allowance used up (minutes away): pieces stop waiting and fail
        // fast, to the offline engine when there is one.
        let mut long = Window::default();
        long.refused(0, 12 * 60_000, Limit::AudioPerHour, None);
        assert!(long.piece_ok(1_000, GROQ, 4.0));
        assert!(!long.preview_ok(1_000, GROQ));
        // A higher tier's limit, as named in the 429, is used from then on.
        for i in 0..30 {
            w.record(6_000 + i * 100, 3.0, GROQ);
        }
        assert_eq!(w.wait_ms(10_000, GROQ), 0);
    }

    #[test]
    fn pieces_keep_below_the_limit() {
        // Talking for three minutes with a pause every 3.5 s: the chunker
        // asks every 300 ms whether it may cut.
        let mut w = Window::default();
        let mut sent = Vec::new();
        let mut pending_since = 0u64;
        let mut t = 0u64;
        while t < 180_000 {
            let piece_s = (t - pending_since) as f32 / 1000.0;
            if piece_s >= 3.5 && w.piece_ok(t, GROQ, piece_s) {
                assert_eq!(w.wait_ms(t, GROQ), 0, "a piece never waits for a slot");
                w.record(t, piece_s, GROQ);
                w.piece_sent(t);
                sent.push(t);
                pending_since = t;
            }
            t += 300;
        }
        // At most 12 a minute, at least 5 s apart: 8 left for the rest.
        for (i, s) in sent.iter().enumerate() {
            let in_minute = sent[..=i].iter().filter(|x| s - *x < 60_000).count();
            assert!(in_minute <= 12, "{in_minute} pieces in a minute");
        }
        assert!(sent.windows(2).all(|p| p[1] - p[0] >= 5_000));
        assert!(sent.len() >= 30, "pieces still flow: {}", sent.len());
        // The end of the dictation and a retry still fit right away.
        assert_eq!(w.wait_ms(t, GROQ), 0);
    }

    #[test]
    fn pieces_grow_when_the_hour_fills() {
        let mut w = Window::default();
        for i in 0..400 {
            w.record(i * 5_000, 10.0, GROQ);
        }
        let now = 400 * 5_000 + 10_000;
        assert!(w.billed_last_hour(now) > 3_600.0);
        assert!(!w.piece_ok(now, GROQ, 4.0));
        assert!(w.piece_ok(now, GROQ, 10.5));
    }

    #[test]
    fn preview_only_with_room() {
        let mut w = Window::default();
        for i in 0..9 {
            w.record(i * 1000, 3.0, GROQ);
        }
        assert!(w.preview_ok(9_000, GROQ));
        w.record(9_000, 3.0, GROQ);
        assert!(!w.preview_ok(9_500, GROQ));
        assert!(w.preview_ok(60_500, GROQ));
    }

    #[test]
    fn says_which_limit() {
        let m = message("Groq", Limit::AudioPerHour, Some(Duration::from_secs(700)));
        assert!(m.contains("hourly") && m.contains("12 minutes") && m.contains("Offline"), "{m}");
        let m = message("Groq", Limit::RequestsPerMinute, Some(Duration::from_secs(3)));
        assert!(m.contains("Wait a few seconds"), "{m}");
        assert!(message("Groq", Limit::AudioPerDay, None).contains("daily"));
        assert_eq!(in_words(Duration::from_secs(40)), "about 40 seconds");
        assert_eq!(in_words(Duration::from_secs(5 * 3600)), "about 5 hours");
    }

    #[test]
    fn only_known_providers_are_paced() {
        assert!(limits_for("openai", Kind::Speech).is_none());
        assert!(limits_for("deepgram", Kind::Speech).is_none());
        assert!(limits_for("groq", Kind::Speech).is_some());
    }
}
