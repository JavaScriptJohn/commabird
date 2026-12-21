//! Google Calendar: names a recorded call after the meeting it was part of
//! and lists who else was invited. Connected on its own (Settings > Calls),
//! apart from the CommaBird account, with read-only access to calendar events;
//! the refresh token stays in the system's credential store, and CommaBird asks
//! Google only about the minutes around each call it saves.

use crate::calevent::{self, CallEvent};
use parking_lot::Mutex;
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const SCOPE: &str = "openid email https://www.googleapis.com/auth/calendar.events.readonly";
const REFRESH: &str = "calendar:refresh-token";
const EMAIL: &str = "calendar:email";

static TOKEN: Mutex<Option<(String, Instant)>> = Mutex::new(None);
static CONNECTING: AtomicBool = AtomicBool::new(false);

/// The Google account whose calendar names calls, when one is connected.
pub fn connected() -> Option<String> {
    if !crate::account::configured() {
        return None;
    }
    crate::keys::get_secret(REFRESH)?;
    Some(crate::keys::get_secret(EMAIL).unwrap_or_default())
}

/// The email in a Google ID token.
fn email_in(id_token: &str) -> Option<String> {
    use base64::Engine;
    let payload = id_token.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?;
    let v: Value = serde_json::from_slice(&bytes).ok()?;
    v["email"].as_str().map(str::to_string)
}

/// Connects a Google Calendar: consent in the browser (through `open`),
/// then one look at the calendar to be sure it works. Returns the account's
/// email.
pub async fn connect(open: impl FnOnce(&str) -> Result<(), String>) -> Result<String, String> {
    if CONNECTING.swap(true, Ordering::SeqCst) {
        return Err("Google is already open in your browser.".into());
    }
    let result = connect_inner(open).await;
    CONNECTING.store(false, Ordering::SeqCst);
    result
}

async fn connect_inner(open: impl FnOnce(&str) -> Result<(), String>) -> Result<String, String> {
    let c = crate::account::consent(
        SCOPE,
        "&access_type=offline&prompt=consent",
        "Google Calendar is connected. You can close this tab and go back to CommaBird.",
        open,
    )
    .await?;
    let v = crate::account::tokens(&c).await?;
    let granted = v["scope"].as_str().unwrap_or_default();
    if !granted.contains("calendar") {
        return Err("CommaBird needs to see your calendar events to name calls. Try again and leave that box ticked.".into());
    }
    let refresh = v["refresh_token"].as_str().filter(|r| !r.is_empty()).ok_or("Google didn't finish connecting. Try again.")?;
    let access = v["access_token"].as_str().unwrap_or_default().to_string();
    let email = v["id_token"].as_str().and_then(email_in).unwrap_or_default();
    let secs = v["expires_in"].as_u64().unwrap_or(3600);
    // One look at the next hour, so a calendar that can't be read says so now.
    let now = crate::sync::now_ms();
    events(&access, now, now + 3_600_000).await?;
    crate::keys::set_secret(REFRESH, refresh)?;
    crate::keys::set_secret(EMAIL, &email)?;
    *TOKEN.lock() = Some((access, Instant::now() + Duration::from_secs(secs.saturating_sub(120).max(60))));
    crate::diag::log("google calendar connected");
    Ok(email)
}

/// Forgets the calendar here and asks Google to take CommaBird's access away.
pub async fn disconnect() {
    if !crate::account::configured() {
        return;
    }
    let refresh = crate::keys::get_secret(REFRESH);
    crate::keys::delete_secret(REFRESH);
    crate::keys::delete_secret(EMAIL);
    *TOKEN.lock() = None;
    if let Some(r) = refresh {
        let _ = crate::pipeline::client()
            .post("https://oauth2.googleapis.com/revoke")
            .form(&[("token", r.as_str())])
            .timeout(Duration::from_secs(8))
            .send()
            .await;
    }
}

async fn access_token() -> Result<String, String> {
    if !crate::account::configured() {
        return Err("Calendar is unavailable in this build.".into());
    }
    if let Some((t, until)) = TOKEN.lock().clone() {
        if Instant::now() < until {
            return Ok(t);
        }
    }
    let refresh = crate::keys::get_secret(REFRESH).ok_or("Google Calendar isn't connected.")?;
    let v = match crate::account::google_refresh(&refresh).await {
        Ok(v) => v,
        Err(None) => {
            // Access was taken away (in the Google account, or it expired).
            crate::keys::delete_secret(REFRESH);
            return Err("Google Calendar was disconnected. Connect it again in Settings.".into());
        }
        Err(Some(e)) => return Err(e),
    };
    let token = v["access_token"].as_str().filter(|t| !t.is_empty()).ok_or("Google didn't send a calendar token.")?.to_string();
    let secs = v["expires_in"].as_u64().unwrap_or(3600);
    *TOKEN.lock() = Some((token.clone(), Instant::now() + Duration::from_secs(secs.saturating_sub(120).max(60))));
    Ok(token)
}

/// The primary calendar's events between two times, as the API lists them.
async fn events(token: &str, from_ms: i64, to_ms: i64) -> Result<Value, String> {
    let url = format!(
        "https://www.googleapis.com/calendar/v3/calendars/primary/events?timeMin={}&timeMax={}&singleEvents=true&maxResults=20&fields={}",
        urlencoding::encode(&calevent::rfc3339(from_ms)),
        urlencoding::encode(&calevent::rfc3339(to_ms)),
        urlencoding::encode("items(status,eventType,summary,start,end,attendees,hangoutLink,conferenceData/entryPoints/uri)"),
    );
    let res = crate::pipeline::client()
        .get(url)
        .bearer_auth(token)
        .timeout(Duration::from_secs(8))
        .send()
        .await
        .map_err(|e| format!("Couldn't reach Google Calendar: {e}"))?;
    let status = res.status();
    let body = res.text().await.unwrap_or_default();
    if status.is_success() {
        return serde_json::from_str(&body).map_err(|_| "Google Calendar sent something unexpected.".to_string());
    }
    crate::diag::log(&format!("google calendar: {status} {}", body.chars().take(300).collect::<String>()));
    if body.contains("accessNotConfigured") || body.contains("SERVICE_DISABLED") || body.contains("has not been used") {
        return Err("Google Calendar isn't switched on for CommaBird yet.".into());
    }
    if status == reqwest::StatusCode::UNAUTHORIZED {
        *TOKEN.lock() = None;
    }
    Err(format!("Google Calendar said {status}."))
}

/// The event a call from `start_ms` to `end_ms` was part of, when a
/// calendar is connected and it has one.
pub async fn event_for(start_ms: i64, end_ms: i64) -> Result<Option<CallEvent>, String> {
    if crate::keys::get_secret(REFRESH).is_none() {
        return Ok(None);
    }
    let token = access_token().await?;
    // Events from a little before the call to a little after it.
    let list = events(&token, start_ms - 5 * 60_000, end_ms + 10 * 60_000).await?;
    Ok(calevent::pick(&list, start_ms, end_ms))
}
