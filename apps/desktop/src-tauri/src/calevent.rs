//! Which calendar event a recorded call was part of: of the Google Calendar
//! events around it, the one it overlaps most, with its title and who else
//! was invited. calendar.rs fetches the events; this file only reads them.
//!
//! Platform-free (std + serde_json): engine-tests runs it.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The event a call was part of, kept on its transcript.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CallEvent {
    pub title: String,
    /// Everyone else invited: their names, or emails when there's no name.
    pub people: Vec<String>,
}

const MIN: i64 = 60_000;
/// A call that starts a little early, or runs a little late, still counts.
const EARLY: i64 = 10 * MIN;
const LATE: i64 = 5 * MIN;

/// Year, month and day of a day count since 1970-01-01.
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// Days since 1970-01-01 of a date.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// A time as Google's API takes it: "2026-12-11T15:00:00Z".
pub fn rfc3339(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let (y, m, d) = civil(secs.div_euclid(86_400));
    let s = secs.rem_euclid(86_400);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", s / 3600, (s % 3600) / 60, s % 60)
}

/// "2026-12-11T10:00:00-05:00" (or with Z, or fractions of a second) in ms
/// since the epoch.
pub fn parse_time(s: &str) -> Option<i64> {
    let s = s.trim();
    let num = |a: usize, b: usize| s.get(a..b)?.parse::<i64>().ok();
    let (y, mo, d) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    if s.get(10..11)? != "T" {
        return None;
    }
    let (h, mi, sec) = (num(11, 13)?, num(14, 16)?, num(17, 19)?);
    let mut rest = &s[19..];
    let mut frac_ms = 0;
    if let Some(r) = rest.strip_prefix('.') {
        let digits: String = r.chars().take_while(char::is_ascii_digit).collect();
        frac_ms = format!("{:0<3}", &digits[..digits.len().min(3)]).parse::<i64>().ok()?;
        rest = &r[digits.len()..];
    }
    let offset_min = match rest {
        "Z" | "z" => 0,
        o if o.len() == 6 && (o.starts_with('+') || o.starts_with('-')) => {
            let v = o[1..3].parse::<i64>().ok()? * 60 + o[4..6].parse::<i64>().ok()?;
            if o.starts_with('-') {
                -v
            } else {
                v
            }
        }
        _ => return None,
    };
    let days = days_from_civil(y, mo, d);
    Some(((days * 86_400 + h * 3600 + mi * 60 + sec) - offset_min * 60) * 1000 + frac_ms)
}

/// The event (from a Calendar API events list) that a call from `start_ms`
/// to `end_ms` was part of: the timed event it overlaps most, preferring
/// ones with a meeting link or other people, leaving out events the person
/// declined and all-day ones.
pub fn pick(list: &Value, start_ms: i64, end_ms: i64) -> Option<CallEvent> {
    let mut best: Option<(i64, CallEvent)> = None;
    for ev in list["items"].as_array()?.iter() {
        if ev["status"] == "cancelled" {
            continue;
        }
        if matches!(ev["eventType"].as_str(), Some("workingLocation" | "outOfOffice" | "focusTime" | "birthday")) {
            continue;
        }
        let attendees = ev["attendees"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        if attendees.iter().any(|a| a["self"] == true && a["responseStatus"] == "declined") {
            continue;
        }
        // All-day events have a date, not a dateTime.
        let (Some(a), Some(b)) = (
            ev["start"]["dateTime"].as_str().and_then(parse_time),
            ev["end"]["dateTime"].as_str().and_then(parse_time),
        ) else {
            continue;
        };
        let overlap = (b + LATE).min(end_ms) - (a - EARLY).max(start_ms);
        if overlap <= 0 {
            continue;
        }
        let people: Vec<String> = attendees
            .iter()
            .filter(|p| p["self"] != true && p["resource"] != true)
            .filter_map(|p| {
                let name = p["displayName"].as_str().map(str::trim).filter(|n| !n.is_empty());
                name.or_else(|| p["email"].as_str()).map(str::to_string)
            })
            .collect();
        let title = ev["summary"].as_str().map(str::trim).unwrap_or_default().to_string();
        if title.is_empty() && people.is_empty() {
            continue;
        }
        let linked = ev["hangoutLink"].is_string() || ev["conferenceData"].is_object();
        let score = overlap + if linked { 10 * MIN } else { 0 } + if people.is_empty() { 0 } else { 5 * MIN };
        if best.as_ref().map_or(true, |(s, _)| score > *s) {
            best = Some((score, CallEvent { title, people }));
        }
    }
    best.map(|(_, e)| e)
}

/// The invited people's names as they'd be said, for the call's word list:
/// "Mara Lopez" as it is, "mara.lopez@example.invalid" as "Mara Lopez", and an
/// address that isn't made of a name ("ml@example.invalid") left out.
pub fn spoken_names(people: &[String]) -> Vec<String> {
    let cap = |w: &str| {
        let mut c = w.chars();
        c.next().map(|f| f.to_uppercase().chain(c).collect::<String>()).unwrap_or_default()
    };
    let mut out: Vec<String> = Vec::new();
    for p in people {
        let p = p.trim();
        let name = match p.split_once('@') {
            Some((local, _)) => {
                let parts: Vec<&str> = local.split(['.', '_']).filter(|w| w.chars().all(char::is_alphabetic) && w.chars().count() > 1).collect();
                if parts.len() < 2 {
                    continue;
                }
                parts.iter().map(|w| cap(w)).collect::<Vec<_>>().join(" ")
            }
            None => p.to_string(),
        };
        if !name.is_empty() && !out.iter().any(|o| o.eq_ignore_ascii_case(&name)) {
            out.push(name);
        }
    }
    out.truncate(12);
    out
}

/// What to call one person in a call's lines: their first name, from
/// "Mara Lopez" or "mara.lopez@example.invalid".
pub fn first_name(person: &str) -> String {
    let p = person.trim();
    let word = if let Some((local, _)) = p.split_once('@') {
        local.split(['.', '_', '-', '+']).next().unwrap_or(local)
    } else {
        p.split_whitespace().next().unwrap_or(p)
    };
    let mut c = word.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // Fri, Dec 11, 2026, 15:00 UTC (10:00 in New York).
    const T: i64 = 1_797_001_200_000;

    #[test]
    fn times_round_trip() {
        assert_eq!(rfc3339(T), "2026-12-11T15:00:00Z");
        assert_eq!(parse_time("2026-12-11T15:00:00Z"), Some(T));
        assert_eq!(parse_time("2026-12-11T10:00:00-05:00"), Some(T));
        assert_eq!(parse_time("2026-12-11T20:30:00+05:30"), Some(T));
        assert_eq!(parse_time("2026-12-11T15:00:00.250Z"), Some(T + 250));
        assert_eq!(parse_time("2026-12-11"), None);
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(parse_time(&rfc3339(T - 123_456_000)), Some(T - 123_456_000));
    }

    fn event(title: &str, from: &str, to: &str, extra: Value) -> Value {
        let mut e = json!({
            "status": "confirmed",
            "summary": title,
            "start": { "dateTime": from, "timeZone": "America/New_York" },
            "end": { "dateTime": to, "timeZone": "America/New_York" },
        });
        if let (Some(e), Some(x)) = (e.as_object_mut(), extra.as_object()) {
            e.extend(x.clone());
        }
        e
    }

    #[test]
    fn the_meeting_the_call_was_part_of() {
        let list = json!({ "items": [
            { "summary": "Company holiday", "start": { "date": "2026-12-11" }, "end": { "date": "2026-12-12" } },
            event("Focus time", "2026-12-11T09:00:00-05:00", "2026-12-11T12:00:00-05:00", json!({ "eventType": "focusTime" })),
            event("Lunch", "2026-12-11T09:30:00-05:00", "2026-12-11T10:30:00-05:00", json!({})),
            event("Weekly sync", "2026-12-11T10:00:00-05:00", "2026-12-11T10:30:00-05:00", json!({
                "hangoutLink": "https://meet.google.com/abc-defg-hij",
                "attendees": [
                    { "email": "alex@example.com", "self": true, "responseStatus": "accepted" },
                    { "email": "mara.lopez@example.invalid", "displayName": "Mara Lopez" },
                    { "email": "sam@example.invalid" },
                    { "email": "c_123@resource.calendar.google.com", "displayName": "Room 4", "resource": true }
                ]
            })),
        ]});
        // A call from 9:58 to 10:24.
        let e = pick(&list, T - 2 * MIN, T + 24 * MIN).unwrap();
        assert_eq!(e.title, "Weekly sync");
        assert_eq!(e.people, vec!["Mara Lopez".to_string(), "sam@example.invalid".to_string()]);
    }

    #[test]
    fn declined_and_far_events_are_left_out() {
        let list = json!({ "items": [
            event("Board meeting", "2026-12-11T10:00:00-05:00", "2026-12-11T11:00:00-05:00", json!({
                "attendees": [{ "email": "me@example.com", "self": true, "responseStatus": "declined" }]
            })),
            event("Later", "2026-12-11T11:00:00-05:00", "2026-12-11T11:30:00-05:00", json!({})),
        ]});
        assert_eq!(pick(&list, T, T + 20 * MIN), None);
        // A call ending just before an event starts (an early start) counts.
        let e = pick(&list, T + 45 * MIN, T + 52 * MIN).unwrap();
        assert_eq!(e.title, "Later");
        assert_eq!(pick(&json!({}), T, T + MIN), None);
    }

    #[test]
    fn first_names() {
        assert_eq!(first_name("Mara Lopez"), "Mara");
        assert_eq!(first_name("mara.lopez@example.invalid"), "Mara");
        assert_eq!(first_name("sam@example.invalid"), "Sam");
        assert_eq!(first_name("  "), "");
    }

    #[test]
    fn invited_names_join_the_call_words() {
        let people = vec!["Mara Lopez".to_string(), "sam.okafor@example.invalid".to_string(), "ml@example.invalid".to_string(), "mara lopez".to_string()];
        assert_eq!(super::spoken_names(&people), ["Mara Lopez", "Sam Okafor"]);
    }
}
