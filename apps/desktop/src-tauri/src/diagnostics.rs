//! Manually shared diagnostics. The only input is a bounded in-memory
//! timeline of fixed decisions. Never open the log file or send log lines.

use parking_lot::Mutex;
use serde::Serialize;
use std::collections::VecDeque;

const LIMIT: usize = 24;

// Every value is a constant. Even a provider error containing a transcript,
// a file path or a second line can never be returned by this function.
fn decision(line: &str) -> Option<&'static str> {
    Some(match line {
        "cleanup: applied" => "Cleanup applied",
        "cleanup: kept original" => "Cleanup kept original",
        "cleanup: skipped short dictation" => "Short dictation",
        "cleanup: punctuated short reply" => "Short reply punctuated",
        "cleanup: combined with transcription" => "Combined transcription and cleanup",
        "cleanup: disabled by settings or style" => "Cleanup off",
        "cleanup: verbatim" => "Verbatim style",
        "cleanup: provider unavailable, kept original" => "Cleanup unavailable",
        "paste check: original window or control changed" => "Window or control changed",
        "paste check: initial focus unavailable" => "Initial focus unavailable",
        "paste check: original focus lost or unconfirmed during lookup" => "Focus lost during lookup",
        "paste check: native control changed or unavailable" => "Native control unavailable",
        "paste check: could not confirm the focused field" => "Field unconfirmed",
        "paste check: field, window or selection changed" => "Field or selection changed",
        "live typing: waiting for polished text because the draft couldn't be verified here" => "Live typing deferred",
        "dictation delivery finished" => "Delivery finished",
        "dictation failed" => "Dictation failed",
        "dictation without speech" => "No speech detected",
        _ if line.starts_with("dictation started: ") => "Dictation started",
        _ if line.starts_with("dictation cancelled after ") => "Dictation canceled",
        _ if line.starts_with("rate limited") => "Speech provider busy",
        _ if line.starts_with("cleanup answer rejected (") => "Cleanup rejected",
        _ if line.starts_with("paste check: initial lookup stopped because ") => "Focus lookup stopped",
        _ if line.starts_with("live typing paused for this dictation: ") => "Live typing paused",
        _ if line.starts_with("live typing end: ") && line.ends_with("kept it and added the rest") => {
            "Live draft retained"
        }
        _ if line.starts_with("live typing end: ") => "Live typing finished",
        _ if line.starts_with("clipboard: no app read ") || line.starts_with("clipboard: no read in time ") => {
            "Paste unconfirmed"
        }
        _ if line.starts_with("clipboard: the clipboard changed ") => "Clipboard changed",
        _ if line.starts_with("clipboard: read by the app ") => "App read clipboard",
        _ if line.starts_with("dictation left in History: ") => "Saved to History",
        _ => return None,
    })
}

#[derive(Default)]
struct Timeline(VecDeque<&'static str>);

impl Timeline {
    // Show the effective per-app selection without naming the app, model,
    // provider or endpoint. A later event says whether cleanup actually ran.
    fn selection(&mut self, cfg: &crate::config::NativeConfig) {
        if !cfg.cleanup.enabled {
            return;
        }
        match cfg.style() {
            "natural" => self.push("Natural style"),
            "casual" => self.push("Casual style"),
            "polished" => self.push("Polished style"),
            _ => {}
        }
        match cfg.cleanup.api.as_str() {
            "apple" | "local" => self.push("On-device cleanup selected"),
            "gemini" | "openai" => self.push("API cleanup selected"),
            _ => {}
        }
    }

    fn observe(&mut self, line: &str) {
        let Some(event) = decision(line) else { return };
        self.push(event);
        // Keep the cause of a paused or failed paste without copying any
        // part of its error message into the report.
        if let Some(reason) = line
            .strip_prefix("live typing paused for this dictation: ")
            .or_else(|| line.strip_prefix("dictation left in History: "))
        {
            match reason {
                "The destination changed." => self.push("Destination changed"),
                "A key is still held down." | "A modifier key was still held." => self.push("Key still held"),
                "The app didn't read the previous paste." => self.push("Previous paste unread"),
                "The field changed or the paste shortcut was blocked." => {
                    self.push("Field changed or shortcut blocked")
                }
                _ => {}
            }
        }
    }

    fn push(&mut self, event: &'static str) {
        if self.0.len() == LIMIT {
            self.0.pop_front();
        }
        self.0.push_back(event);
    }

    fn snapshot(&self) -> Preview {
        Preview {
            report: Report {
                version: env!("CARGO_PKG_VERSION"),
                platform: std::env::consts::OS,
                events: self.0.iter().copied().collect(),
            },
        }
    }
}

static TIMELINE: Mutex<Timeline> = Mutex::new(Timeline(VecDeque::new()));

pub fn observe(line: &str) {
    TIMELINE.lock().observe(line);
}

// Only fixed labels may appear in a public desktop test failure.
#[cfg(all(test, windows))]
pub(crate) fn last_test_decision() -> Option<&'static str> {
    TIMELINE.lock().0.back().copied()
}

pub fn selection(cfg: &crate::config::NativeConfig) {
    TIMELINE.lock().selection(cfg);
}

#[derive(Clone, Serialize)]
struct Report {
    version: &'static str,
    platform: &'static str,
    events: Vec<&'static str>,
}

#[derive(Clone, Serialize)]
pub struct Preview {
    report: Report,
}

#[tauri::command]
pub fn review_diagnostics(window: tauri::WebviewWindow) -> Result<Preview, ()> {
    if window.label() != "main" {
        return Err(());
    }
    Ok(TIMELINE.lock().snapshot())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_the_effective_style_without_reporting_the_app_or_provider() {
        let mut history = Timeline::default();
        let mut cfg = crate::config::NativeConfig::default();
        cfg.cleanup.enabled = true;
        cfg.cleanup_allowed = true;
        cfg.style_prompts.insert("polished".into(), "Private prompt".into());
        cfg.system_prompt = "Private prompt".into();
        cfg.cleanup.provider = "Private provider".into();
        cfg.cleanup.base_url = "Private endpoint".into();
        history.selection(&cfg);
        cfg.default_style = "Private style".into();
        cfg.system_prompt.clear();
        cfg.cleanup.api = "Private API".into();
        history.selection(&cfg);
        cfg.cleanup.enabled = false;
        cfg.cleanup.api = "local".into();
        history.selection(&cfg);
        assert_eq!(history.snapshot().report.events, ["Polished style", "API cleanup selected"]);
    }

    #[test]
    fn only_decisions_survive_even_when_a_message_includes_private_data() {
        let mut history = Timeline::default();
        for line in [
            "dictation started: hotkey Secret, type as you talk true",
            "offline model: Secret\ncleanup: applied",
            "cleanup: applied Secret",
            "screen at start: Secret",
            "live typing paused for this dictation: A modifier key was still held.",
            "paste check: field, window or selection changed",
            "dictation left in History: The destination changed.",
            "dictation left in History: Secret",
            "clipboard: no app read the paste in 400 ms, the dictation stays on the clipboard",
        ] {
            history.observe(line);
        }
        let preview = history.snapshot();
        let value = serde_json::to_value(&preview.report).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "version": env!("CARGO_PKG_VERSION"), "platform": std::env::consts::OS,
                "events": ["Dictation started", "Live typing paused", "Key still held", "Field or selection changed",
                           "Saved to History", "Destination changed", "Saved to History", "Paste unconfirmed"]
            })
        );
        assert!(!value.to_string().contains("Secret"));
    }

    #[test]
    fn a_local_review_is_bounded_and_frozen() {
        let mut history = Timeline::default();
        assert!(history.snapshot().report.events.is_empty());
        history.observe("dictation failed");
        for _ in 0..LIMIT {
            history.observe("cleanup: applied");
        }
        let first = history.snapshot();
        history.observe("dictation failed");
        assert_eq!(first.report.events, vec!["Cleanup applied"; LIMIT]);
        assert_ne!(first.report.events, history.snapshot().report.events);
        let json = serde_json::to_value(&first).unwrap();
        assert_eq!(json.as_object().unwrap().len(), 1);
        assert!(json.get("report").is_some());
    }
}
