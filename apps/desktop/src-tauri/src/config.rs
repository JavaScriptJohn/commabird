//! What the settings window saves and the dictation pipeline reads.
//!
//! The web UI owns the user's choices (`settings`, shaped like `UserSettings`
//! in packages/core) and resolves them into `NativeConfig`, a flattened
//! contract with everything the pipeline needs. Rust only reads `config` and
//! `prefs`; `settings` is stored as-is so the UI can restore itself.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Endpoint {
    pub provider: String,
    pub api: String,
    pub base_url: String,
    pub model: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cleanup {
    pub enabled: bool,
    pub provider: String,
    pub api: String,
    pub base_url: String,
    pub model: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeConfig {
    pub stt: Endpoint,
    pub cleanup: Cleanup,
    #[serde(default = "auto")]
    pub language: String,
    #[serde(default)]
    pub dictionary: Vec<String>,
    #[serde(default)]
    pub system_prompt: String,
    /// Desktop: the cleanup prompt for each style, so the style can follow
    /// the app being dictated into. Keys: natural, polished, casual, verbatim.
    #[serde(default)]
    pub style_prompts: std::collections::HashMap<String, String>,
    /// Desktop: the user's chosen style, used when an app has no rule.
    #[serde(default)]
    pub default_style: String,
    /// Desktop: whether cleanup is switched on at all (before style).
    #[serde(default = "yes")]
    pub cleanup_allowed: bool,
    /// Words read off the screen for one dictation (also in `dictionary`).
    #[serde(skip)]
    pub screen_words: Vec<String>,
}

fn yes() -> bool {
    true
}

impl NativeConfig {
    /// A per-app rule changes the active prompt without changing the default.
    pub fn style(&self) -> &str {
        self.style_prompts
            .iter()
            .find(|(_, prompt)| **prompt == self.system_prompt)
            .map(|(name, _)| name.as_str())
            .unwrap_or(&self.default_style)
    }
}

fn auto() -> String {
    "auto".into()
}

impl Default for NativeConfig {
    fn default() -> Self {
        NativeConfig {
            stt: Endpoint {
                provider: "local".into(),
                api: "local".into(),
                base_url: String::new(),
                model: "base.en".into(),
            },
            cleanup: Cleanup {
                enabled: false,
                provider: "groq".into(),
                api: "openai".into(),
                base_url: "https://api.groq.com/openai/v1".into(),
                model: "openai/gpt-oss-20b".into(),
            },
            language: auto(),
            dictionary: vec![],
            system_prompt: String::new(),
            style_prompts: Default::default(),
            default_style: "natural".into(),
            cleanup_allowed: false,
            screen_words: vec![],
        }
    }
}

/// Desktop-only preferences.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Prefs {
    /// Accelerator string, e.g. "Ctrl+Shift+Space", or a single key like "RightCtrl".
    pub hotkey: String,
    /// Input device name; empty means the Windows default.
    pub mic: String,
    /// Put the user's clipboard back after pasting.
    pub restore_clipboard: bool,
    /// Soft start/stop sounds.
    pub sounds: bool,
    /// Match the style to the app being dictated into.
    pub per_app_style: bool,
    /// The user's own style per app; wins over the built-in guesses.
    pub app_styles: Vec<AppStyle>,
    /// Say a trigger phrase, get the full text.
    pub snippets: Vec<Snippet>,
    /// Show words in the pill while talking.
    pub live_preview: bool,
    /// Shift + hotkey rewrites the selection or writes from an instruction.
    pub command_mode: bool,
    /// End each dictation with a space, so the next one doesn't run into it.
    pub trailing_space: bool,
    /// Type finished phrases into the app while still talking.
    pub live_typing: bool,
    /// Read names and terms near the cursor to spell them right.
    pub screen_context: bool,
    /// Mute the computer's sound while dictating (opt-in).
    pub mute_while_dictating: bool,
    /// Folder (in a cloud drive) used to sync words, snippets and styles.
    pub sync_folder: String,
    /// When each synced section last changed here, in ms since the epoch.
    pub sync_stamps: SyncStamps,
    /// Keep API keys in the CommaBird account too (an account-wide switch).
    pub sync_keys: bool,
    /// In games: "pause" (CommaBird steps aside), "chat" (dictate into game
    /// chat) or "off" (behave as anywhere else).
    pub game_mode: String,
    /// Game chat: press Enter after typing, to send the message.
    pub game_chat_send: bool,
    /// Apps CommaBird stays out of: the hotkey goes to the app and nothing shows.
    pub ignored_apps: Vec<IgnoredApp>,
    /// When a call app (Discord, Zoom, Teams…) starts using the mic, offer
    /// to record the call.
    pub offer_calls: bool,
    /// Call apps the card never asks about again ("Never" on the card).
    pub never_offer_apps: Vec<String>,
    /// Stop recording a call once its app lets go of the mic.
    pub stop_after_call: bool,
    /// Write notes (key points, decisions, action items) when a call is saved.
    pub call_notes: bool,
    /// Keep the audio of the last few dictations, for Play and Try again.
    pub keep_dictation_audio: bool,
    /// Offer to add a spelling the user fixed by hand (learn.rs).
    pub learn_fixes: bool,
    /// AI tools that use CommaBird (`commabird --mcp`, see mcp.rs) may read calls,
    /// transcribed files and their summaries.
    pub mcp_calls: bool,
    /// ...and dictations too (off until the user turns it on).
    pub mcp_dictations: bool,
    /// Mac: keep only the menu bar icon. This preference stays on this Mac.
    pub hide_dock_icon: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct SyncStamps {
    pub dictionary: i64,
    pub snippets: i64,
    pub app_styles: i64,
    pub voice: i64,
    /// The account's "sync my API keys" switch, and the keys themselves.
    pub keys: i64,
    pub ignored_apps: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppStyle {
    /// FrontApp id (lowercase exe name or bundle id).
    pub app: String,
    pub name: String,
    /// natural | polished | casual | verbatim
    pub style: String,
}

/// An app CommaBird ignores. Ids only mean something on the kind of computer
/// they came from, so each carries its platform and the others are kept
/// (and synced) but never matched.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct IgnoredApp {
    /// FrontApp id: lowercase exe name (Windows), bundle id (Mac) or
    /// window class (Linux).
    pub app: String,
    pub name: String,
    /// The program or .app it was picked from, for its icon.
    pub path: String,
    /// "windows", "macos" or "linux".
    pub platform: String,
}

impl IgnoredApp {
    /// Whether this entry is the app `id` (a FrontApp id) on a `platform` computer.
    pub fn matches(&self, id: &str, platform: &str) -> bool {
        !id.is_empty() && self.platform == platform && self.app.eq_ignore_ascii_case(id)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Snippet {
    pub trigger: String,
    pub text: String,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            hotkey: DEFAULT_HOTKEY.into(),
            mic: String::new(),
            restore_clipboard: true,
            sounds: true,
            per_app_style: true,
            app_styles: vec![],
            snippets: vec![],
            live_preview: true,
            command_mode: true,
            trailing_space: true,
            live_typing: false,
            screen_context: false,
            mute_while_dictating: false,
            sync_folder: String::new(),
            sync_stamps: SyncStamps::default(),
            sync_keys: false,
            game_mode: "pause".into(),
            game_chat_send: false,
            ignored_apps: vec![],
            offer_calls: false,
            never_offer_apps: vec![],
            stop_after_call: true,
            call_notes: true,
            keep_dictation_audio: false,
            learn_fixes: true,
            mcp_calls: false,
            mcp_dictations: false,
            hide_dock_icon: false,
        }
    }
}

/// Keep native data, key storage and global shortcuts separate from installed copies.
pub const APP_ID: &str = "app.commabird.source";
pub const DEFAULT_HOTKEY: &str = "Ctrl+Alt+KeyJ";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Stored {
    /// Opaque to Rust: the UI's `UserSettings`.
    pub settings: serde_json::Value,
    pub prefs: Prefs,
    pub config: NativeConfig,
    pub onboarded: bool,
    /// Bumped when setup gains a step everyone should see once (2 = microphone).
    pub setup_version: u32,
    /// Where the pill and the call card were dragged to; none means their
    /// default spots. Kept here, not in `prefs`, so a settings save can't undo
    /// a drag and they aren't synced.
    pub pill_spot: Option<ScreenSpot>,
    pub callcard_spot: Option<ScreenSpot>,
}

/// A window's centre as a fraction of the screen's work area (0 to 1 across
/// and down), so a corner stays a corner on any screen.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct ScreenSpot {
    pub x: f64,
    pub y: f64,
}

pub const SETUP_VERSION: u32 = 2;

pub fn load(path: &PathBuf) -> Stored {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save(path: &PathBuf, stored: &Stored) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(stored)?)?;
    std::fs::rename(tmp, path)
}

#[cfg(test)]
mod tests {
    use super::{IgnoredApp, Prefs};

    #[test]
    fn dock_icon_stays_until_hidden() {
        // Settings saved before the option existed.
        let old: Prefs = serde_json::from_str(r#"{"sounds":false}"#).unwrap();
        assert!(!old.hide_dock_icon);
        let hidden: Prefs = serde_json::from_str(r#"{"hideDockIcon":true}"#).unwrap();
        assert!(hidden.hide_dock_icon);
        assert_eq!(serde_json::to_value(hidden).unwrap()["hideDockIcon"], true);
    }

    #[test]
    fn source_build_has_its_own_identity_and_no_update_feed() {
        let cfg: serde_json::Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert_eq!(super::APP_ID, "app.commabird.source");
        assert_eq!(cfg["identifier"], super::APP_ID);
        assert_eq!(cfg["productName"], "CommaBird Source");
        assert_eq!(cfg["bundle"]["macOS"]["signingIdentity"], "-");
        assert_eq!(cfg["bundle"]["createUpdaterArtifacts"], false);
        assert!(cfg["plugins"].get("updater").is_none());
    }

    #[test]
    fn source_build_starts_local_with_sharing_disabled() {
        let stored: super::Stored = serde_json::from_str(r#"{"prefs":{}}"#).unwrap();
        let p = stored.prefs;
        assert_eq!(p.hotkey, "Ctrl+Alt+KeyJ");
        assert!(p.sync_folder.is_empty() && !p.sync_keys);
        assert!(!p.screen_context && !p.live_typing && !p.offer_calls);
        assert!(!p.keep_dictation_audio && !p.mcp_calls && !p.mcp_dictations);
        assert_eq!(stored.config.stt.api, "local");
        assert!(stored.config.stt.base_url.is_empty());
        assert!(!stored.config.cleanup.enabled && !stored.config.cleanup_allowed);
    }

    fn entry(app: &str, platform: &str) -> IgnoredApp {
        IgnoredApp { app: app.into(), name: app.into(), path: String::new(), platform: platform.into() }
    }

    #[test]
    fn ignored_apps_match_only_their_kind_of_computer() {
        assert!(entry("photoshop", "windows").matches("photoshop", "windows"));
        assert!(entry("photoshop", "windows").matches("Photoshop", "windows"));
        assert!(!entry("photoshop", "windows").matches("photoshop", "macos"));
        assert!(entry("com.adobe.photoshop", "macos").matches("com.adobe.photoshop", "macos"));
        assert!(entry("gimp", "linux").matches("gimp", "linux"));
        assert!(!entry("photoshop", "windows").matches("slack", "windows"));
        assert!(!entry("", "windows").matches("", "windows"));
    }
}
