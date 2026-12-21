//! Recent dictations, kept on this computer only. Shaped like `HistoryEntry`
//! in packages/core so the UI can read it directly.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub id: String,
    pub text: String,
    pub raw: String,
    pub created_at: u64,
    pub duration_ms: u64,
    pub words: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The app it was dictated into ("Slack").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    /// Stable id of that app, for per-app style rules.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_id: Option<String>,
    /// The cleanup style used (natural, polished, casual, verbatim).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    /// Made in command mode (a rewrite or written from an instruction).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<bool>,
    /// Its audio is still kept (the last few are), for Play and Try again.
    /// Worked out again whenever History is read, never trusted from disk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_audio: Option<bool>,
    /// The language it was in ("en"), when the speech model said and enough
    /// was said to go by. The next dictations are held to what these agree
    /// on (see hearing.rs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lang: Option<String>,
}

impl Entry {
    pub fn new(text: String, raw: String, duration_ms: u64, latency_ms: u64, error: Option<String>) -> Entry {
        let created_at = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
        Entry {
            id: uuid::Uuid::new_v4().to_string(),
            words: text.split_whitespace().count(),
            text,
            raw,
            created_at,
            duration_ms,
            latency_ms: Some(latency_ms),
            error,
            app: None,
            app_id: None,
            style: None,
            command: None,
            has_audio: None,
            lang: None,
        }
    }
}

pub fn load(path: &PathBuf) -> Vec<Entry> {
    std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

/// Writes History through a temporary file, so a crash or power cut in the
/// middle never leaves half a file (which would read back as no History).
pub fn save(path: &PathBuf, entries: &[Entry]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let bytes = serde_json::to_vec(entries)?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, &bytes)?;
    if std::fs::rename(&tmp, path).is_err() {
        // Something holds the file in a way that blocks replacing it: write
        // it in place as before rather than not at all.
        let _ = std::fs::remove_file(&tmp);
        std::fs::write(path, &bytes)?;
    }
    Ok(())
}
