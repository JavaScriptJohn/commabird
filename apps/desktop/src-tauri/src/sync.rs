//! Keeps your words, snippets and per-app styles the same on every computer.
//! Two ways: your CommaBird account (sign in with Google, see account.rs), or a
//! small file in a folder your cloud drive already syncs (OneDrive, iCloud
//! Drive, Google Drive, Dropbox). Each section carries the time it last
//! changed, and the newer side wins. The account also carries Voice & AI
//! choices, and API keys when you switch that on. History never leaves.

use crate::config::{AppStyle, IgnoredApp, Snippet, Stored};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Section<T> {
    pub stamp: i64,
    pub items: T,
}

/// API keys in the account. `on` is the account-wide switch, so turning it
/// off on one computer turns it off everywhere and clears the keys.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct KeySet {
    pub on: bool,
    pub keys: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SyncFile {
    pub version: u32,
    pub dictionary: Section<Vec<String>>,
    pub snippets: Section<Vec<Snippet>>,
    pub app_styles: Section<Vec<AppStyle>>,
    /// Apps CommaBird stays out of, for every kind of computer.
    pub ignored_apps: Section<Vec<IgnoredApp>>,
    /// Account only: the Voice & AI choices (see `VOICE_FIELDS`).
    pub voice: Section<Map<String, Value>>,
    /// Account only.
    pub keys: Section<KeySet>,
}

/// The parts of `UserSettings` that make up Voice & AI.
pub const VOICE_FIELDS: [&str; 8] =
    ["sttProvider", "sttModel", "cleanupEnabled", "cleanupProvider", "cleanupModel", "style", "language", "customBaseUrl"];

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

pub fn file_in(folder: &str) -> PathBuf {
    Path::new(folder).join("CommaBird Source").join("sync.json")
}

fn dictionary_of(s: &Stored) -> Vec<String> {
    s.settings
        .get("dictionary")
        .and_then(|d| serde_json::from_value(d.clone()).ok())
        .unwrap_or_default()
}

fn settings_obj(s: &mut Stored) -> &mut Map<String, Value> {
    if !s.settings.is_object() {
        s.settings = Value::Object(Map::new());
    }
    s.settings.as_object_mut().expect("settings is an object")
}

fn set_dictionary(s: &mut Stored, words: Vec<String>) {
    settings_obj(s).insert("dictionary".into(), serde_json::json!(words));
}

fn voice_of(s: &Stored) -> Map<String, Value> {
    VOICE_FIELDS.iter().filter_map(|f| s.settings.get(*f).map(|v| (f.to_string(), v.clone()))).collect()
}

/// Whether a Voice & AI value only works on one kind of computer: Apple
/// speech and Apple Intelligence on a Mac, offline cleanup (llama.cpp) on a
/// PC. Each computer keeps its own choice for those.
fn platform_only(field: &str, v: Option<&Value>, on_mac: bool) -> bool {
    let v = v.and_then(Value::as_str).unwrap_or_default();
    let mac_only = matches!(v, "apple" | "on-device");
    let pc_only = field == "cleanupProvider" && v == "local";
    if on_mac {
        pc_only
    } else {
        mac_only
    }
}

/// `platform_only` for a field of `voice`, where a model counts as its
/// provider's: the offline cleanup models only exist under `local`.
fn foreign_in(field: &str, voice: &Map<String, Value>, on_mac: bool) -> bool {
    let provider = match field {
        "cleanupModel" => "cleanupProvider",
        "sttModel" => "sttProvider",
        f => f,
    };
    platform_only(field, voice.get(field), on_mac) || platform_only(provider, voice.get(provider), on_mac)
}

fn set_voice(s: &mut Stored, voice: &Map<String, Value>) {
    // A choice this computer can't run (Apple's engines on a PC, offline
    // cleanup on a Mac) leaves this computer's own choice in place.
    let mac = cfg!(target_os = "macos");
    let foreign = |f: &str| platform_only(f, voice.get(f), mac);
    let (skip_cleanup, skip_stt) = (foreign("cleanupProvider"), foreign("sttProvider"));
    let obj = settings_obj(s);
    for f in VOICE_FIELDS {
        if (skip_cleanup && (f == "cleanupProvider" || f == "cleanupModel")) || (skip_stt && (f == "sttProvider" || f == "sttModel")) {
            continue;
        }
        if let Some(v) = voice.get(f) {
            obj.insert(f.into(), v.clone());
        }
    }
}

/// Whether the Voice & AI choices changed in a way worth syncing. A computer
/// repairing a choice it was sent but can't run (a PC given Apple
/// Intelligence, a Mac given offline cleanup) isn't a choice of its own, so
/// it doesn't overwrite the other computer's.
fn voice_changed(old: &Map<String, Value>, new: &Map<String, Value>, mac: bool) -> bool {
    VOICE_FIELDS.iter().any(|f| {
        let (a, b) = (old.get(*f), new.get(*f));
        a != b && !(foreign_in(f, old, mac) || foreign_in(f, new, mac))
    })
}

fn same<T: Serialize>(a: &T, b: &T) -> bool {
    serde_json::to_value(a).ok() == serde_json::to_value(b).ok()
}

/// Called when settings are saved: marks the sections that changed.
pub fn stamp_changes(old: &Stored, new: &mut Stored) {
    let mut stamps = old.prefs.sync_stamps.clone();
    let now = now_ms();
    if !same(&dictionary_of(old), &dictionary_of(new)) {
        stamps.dictionary = now;
    }
    if !same(&old.prefs.snippets, &new.prefs.snippets) {
        stamps.snippets = now;
    }
    if !same(&old.prefs.app_styles, &new.prefs.app_styles) {
        stamps.app_styles = now;
    }
    if !same(&old.prefs.ignored_apps, &new.prefs.ignored_apps) {
        stamps.ignored_apps = now;
    }
    if voice_changed(&voice_of(old), &voice_of(new), cfg!(target_os = "macos")) {
        stamps.voice = now;
    }
    if old.prefs.sync_keys != new.prefs.sync_keys {
        stamps.keys = now;
    }
    new.prefs.sync_stamps = stamps;
}

fn read(path: &Path) -> Option<SyncFile> {
    std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str(&s).ok())
}

fn write(path: &Path, f: &SyncFile) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("Couldn't use that folder: {e}"))?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(f).unwrap_or_default()).map_err(|e| format!("Couldn't write the sync file: {e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("Couldn't write the sync file: {e}"))
}

/// One pass through the sync folder. Pulls newer sections into `stored`,
/// pushes newer local ones to the file. Returns true when `stored` changed.
/// The folder never carries Voice & AI or keys.
pub fn sync(stored: &mut Stored) -> Result<bool, String> {
    let folder = stored.prefs.sync_folder.clone();
    if folder.trim().is_empty() {
        return Ok(false);
    }
    if !Path::new(&folder).is_dir() {
        return Err("The sync folder isn't available right now.".into());
    }
    let path = file_in(&folder);
    let before = stored.prefs.sync_stamps.clone();
    let out = merge(stored, read(&path), Scope { account: false, joining: false }, now_ms(), BTreeMap::new);
    if out.changed_file {
        write(&path, &out.file)?;
    }
    Ok(out.changed_local || stored.prefs.sync_stamps != before)
}

#[derive(Clone, Copy)]
pub struct Scope {
    /// Syncing with the account: also Voice & AI, and keys when they're on.
    pub account: bool,
    /// The first sync with an account: each section is merged with what's
    /// there instead of the newer side winning, so nothing is lost.
    pub joining: bool,
}

pub struct Outcome {
    /// What the shared copy should hold now.
    pub file: SyncFile,
    /// `stored` changed beyond its stamps (words, snippets, styles, voice or the key switch).
    pub changed_local: bool,
    /// `file` differs from what was read, so it needs writing.
    pub changed_file: bool,
    /// API keys that came in from the account and should be saved here.
    pub keys_in: BTreeMap<String, String>,
}

/// One section: the newer side wins, or both are merged with `join` (given
/// the remote items, then the local ones) when this computer is joining.
/// Returns the new local items (if they change), the new local stamp, and
/// whether the shared copy changed.
fn section<T: Clone + Serialize>(stamp: i64, local: &T, file: &mut Section<T>, joining: bool, now: i64, join: impl Fn(&T, &T) -> T) -> (Option<T>, i64, bool) {
    let r = file.stamp;
    if (stamp == 0 || joining) && r > 0 {
        let merged = join(&file.items, local);
        let mut changed_file = false;
        if !same(&merged, &file.items) {
            *file = Section { stamp: now.max(r + 1), items: merged.clone() };
            changed_file = true;
        }
        let new_local = (!same(&merged, local)).then_some(merged);
        return (new_local, file.stamp, changed_file);
    }
    if r > stamp {
        let new_local = (!same(&file.items, local)).then(|| file.items.clone());
        return (new_local, r, false);
    }
    if stamp > r || r == 0 {
        let stamp = if stamp == 0 { now } else { stamp };
        *file = Section { stamp, items: local.clone() };
        return (None, stamp, true);
    }
    (None, stamp, false)
}

/// Brings `stored` and the shared copy (`remote`, None when there is none
/// yet) together. `local_keys` reads this computer's API keys; it's only
/// called when keys are part of the sync.
pub fn merge(
    stored: &mut Stored,
    remote: Option<SyncFile>,
    scope: Scope,
    now: i64,
    local_keys: impl FnOnce() -> BTreeMap<String, String>,
) -> Outcome {
    let fresh = remote.is_none();
    let mut file = remote.unwrap_or_default();
    let mut changed_local = false;
    let mut changed_file = fresh;
    let st = stored.prefs.sync_stamps.clone();
    let joining = scope.joining && !fresh;

    let (new, stamp, ch) = section(st.dictionary, &dictionary_of(stored), &mut file.dictionary, joining, now, |a, b| merge_words(a, b));
    if let Some(words) = new {
        set_dictionary(stored, words);
        changed_local = true;
    }
    stored.prefs.sync_stamps.dictionary = stamp;
    changed_file |= ch;

    let local = stored.prefs.snippets.clone();
    let (new, stamp, ch) = section(st.snippets, &local, &mut file.snippets, joining, now, |a, b| merge_by(a, b, |s| s.trigger.trim().to_lowercase()));
    if let Some(items) = new {
        stored.prefs.snippets = items;
        changed_local = true;
    }
    stored.prefs.sync_stamps.snippets = stamp;
    changed_file |= ch;

    let local = stored.prefs.app_styles.clone();
    let (new, stamp, ch) = section(st.app_styles, &local, &mut file.app_styles, joining, now, |a, b| merge_by(a, b, |s| s.app.clone()));
    if let Some(items) = new {
        stored.prefs.app_styles = items;
        changed_local = true;
    }
    stored.prefs.sync_stamps.app_styles = stamp;
    changed_file |= ch;

    let local = stored.prefs.ignored_apps.clone();
    let (new, stamp, ch) =
        section(st.ignored_apps, &local, &mut file.ignored_apps, joining, now, |a, b| merge_by(a, b, |i| format!("{}:{}", i.platform, i.app)));
    if let Some(items) = new {
        stored.prefs.ignored_apps = items;
        changed_local = true;
    }
    stored.prefs.sync_stamps.ignored_apps = stamp;
    changed_file |= ch;

    let mut keys_in = BTreeMap::new();
    if scope.account {
        // Voice & AI: there's nothing sensible to merge, so the account's wins.
        let (new, stamp, ch) = section(st.voice, &voice_of(stored), &mut file.voice, joining, now, |a, _| a.clone());
        if let Some(voice) = new {
            set_voice(stored, &voice);
            changed_local = true;
        }
        stored.prefs.sync_stamps.voice = stamp;
        changed_file |= ch;

        // Keys are read only when they're part of the sync.
        let mine = if stored.prefs.sync_keys || file.keys.items.on { local_keys() } else { BTreeMap::new() };
        let local = KeySet { on: stored.prefs.sync_keys, keys: if stored.prefs.sync_keys { mine.clone() } else { BTreeMap::new() } };
        // Joining an account that has them on: share this computer's keys too
        // (the account's copy wins where both have one).
        let (new, stamp, ch) = section(st.keys, &local, &mut file.keys, joining, now, |a, _| {
            if !a.on {
                return a.clone();
            }
            let mut keys = mine.clone();
            keys.extend(a.keys.clone());
            KeySet { on: true, keys }
        });
        if let Some(set) = new {
            if set.on != stored.prefs.sync_keys {
                stored.prefs.sync_keys = set.on;
                changed_local = true;
            }
            if set.on {
                // Keys only ever arrive; one removed elsewhere stays here.
                keys_in = set.keys.into_iter().filter(|(k, v)| mine.get(k) != Some(v) && !v.trim().is_empty()).collect();
            }
        }
        stored.prefs.sync_stamps.keys = stamp;
        changed_file |= ch;
    }

    file.version = 1;
    Outcome { file, changed_local, changed_file, keys_in }
}

fn merge_words(a: &[String], b: &[String]) -> Vec<String> {
    let mut out = a.to_vec();
    for w in b {
        if !out.iter().any(|x| x.eq_ignore_ascii_case(w)) {
            out.push(w.clone());
        }
    }
    out
}

/// Everything in `a`, plus items of `b` whose key `a` doesn't have.
fn merge_by<T: Clone>(a: &[T], b: &[T], key: impl Fn(&T) -> String) -> Vec<T> {
    let mut out = a.to_vec();
    for item in b {
        if !out.iter().any(|x| key(x) == key(item)) {
            out.push(item.clone());
        }
    }
    out
}

/// Folders that cloud drives usually sync, which exist on this computer.
#[cfg_attr(not(any(windows, target_os = "macos", target_os = "linux")), allow(unused_mut, unused_variables))]
pub fn suggestions() -> Vec<(String, String)> {
    let mut out = Vec::new();
    let Some(home) = home_dir() else { return out };
    let mut add = |name: &str, p: PathBuf| {
        if p.is_dir() && !out.iter().any(|(_, x): &(String, String)| x == &p.display().to_string()) {
            out.push((name.to_string(), p.display().to_string()));
        }
    };
    #[cfg(windows)]
    {
        if let Ok(od) = std::env::var("OneDrive") {
            add("OneDrive", PathBuf::from(od));
        }
        add("OneDrive", home.join("OneDrive"));
        add("Dropbox", home.join("Dropbox"));
        add("iCloud Drive", home.join("iCloudDrive"));
        for letter in ['G', 'H', 'I'] {
            add("Google Drive", PathBuf::from(format!("{letter}:\\My Drive")));
        }
        add("Google Drive", home.join("Google Drive"));
    }
    #[cfg(target_os = "macos")]
    {
        add("iCloud Drive", home.join("Library/Mobile Documents/com~apple~CloudDocs"));
        if let Ok(entries) = std::fs::read_dir(home.join("Library/CloudStorage")) {
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                let label = if name.starts_with("GoogleDrive") {
                    "Google Drive"
                } else if name.starts_with("OneDrive") {
                    "OneDrive"
                } else if name.starts_with("Dropbox") {
                    "Dropbox"
                } else {
                    continue;
                };
                let p = e.path();
                // Google Drive puts your files under "My Drive".
                let p = if p.join("My Drive").is_dir() { p.join("My Drive") } else { p };
                add(label, p);
            }
        }
        add("Dropbox", home.join("Dropbox"));
    }
    #[cfg(target_os = "linux")]
    {
        add("Dropbox", home.join("Dropbox"));
        add("Nextcloud", home.join("Nextcloud"));
        add("OneDrive", home.join("OneDrive"));
        add("Google Drive", home.join("Google Drive"));
        add("pCloud", home.join("pCloudDrive"));
    }
    out
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored_with(folder: &str, words: &[&str]) -> Stored {
        let mut s = Stored::default();
        s.settings = serde_json::json!({ "dictionary": words });
        s.prefs.sync_folder = folder.to_string();
        s
    }

    #[test]
    fn folder_sync_leaves_other_installations_alone() {
        let dir = std::env::temp_dir().join(format!("commabird-source-folder-{}-{}", std::process::id(), now_ms()));
        let existing = dir.join("CommaBird").join("sync.json");
        std::fs::create_dir_all(existing.parent().unwrap()).unwrap();
        std::fs::write(&existing, b"must not be read or replaced").unwrap();
        let folder = dir.to_str().unwrap();
        let mut sample = stored_with(folder, &["Sample"]);
        sync(&mut sample).unwrap();
        assert_eq!(std::fs::read(&existing).unwrap(), b"must not be read or replaced");
        assert!(dir.join("CommaBird Source").join("sync.json").is_file());
        assert_eq!(dictionary_of(&sample), ["Sample"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn second_computer_merges_then_follows_newer_changes() {
        let dir = std::env::temp_dir().join(format!("commabird-sync-test-{}", now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let folder = dir.to_string_lossy().to_string();

        let mut pc = stored_with(&folder, &["Tauri"]);
        sync(&mut pc).unwrap();
        let mut mac = stored_with(&folder, &["Okonkwo"]);
        sync(&mut mac).unwrap();
        assert_eq!(dictionary_of(&mac), vec!["Tauri".to_string(), "Okonkwo".to_string()]);
        sync(&mut pc).unwrap();
        assert_eq!(dictionary_of(&pc), dictionary_of(&mac));

        // A later edit on the Mac wins on the PC.
        let old = mac.clone();
        set_dictionary(&mut mac, vec!["Tauri".into()]);
        std::thread::sleep(std::time::Duration::from_millis(5));
        stamp_changes(&old, &mut mac);
        sync(&mut mac).unwrap();
        sync(&mut pc).unwrap();
        assert_eq!(dictionary_of(&pc), vec!["Tauri".to_string()]);
        let _ = std::fs::remove_dir_all(dir);
    }

    fn keys(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    fn ignored(app: &str, platform: &str) -> IgnoredApp {
        IgnoredApp { app: app.into(), name: app.into(), path: String::new(), platform: platform.into() }
    }

    #[test]
    fn ignored_apps_from_every_computer_are_kept() {
        // A PC and a Mac each ignore an app, then join the same account.
        let mut pc = Stored::default();
        pc.prefs.ignored_apps = vec![ignored("photoshop", "windows")];
        pc.prefs.sync_stamps.ignored_apps = 10;
        let mut mac = Stored::default();
        mac.prefs.ignored_apps = vec![ignored("com.adobe.photoshop", "macos"), ignored("photoshop", "windows")];
        mac.prefs.sync_stamps.ignored_apps = 20;
        let joining = Scope { account: true, joining: true };
        let first = merge(&mut pc, None, joining, 100, BTreeMap::new);
        let second = merge(&mut mac, Some(first.file), joining, 200, BTreeMap::new);
        let keys: Vec<String> = second.file.ignored_apps.items.iter().map(|i| format!("{}:{}", i.platform, i.app)).collect();
        assert_eq!(keys, vec!["windows:photoshop", "macos:com.adobe.photoshop"]);
        // The PC takes the Mac's entry along, though it only ever matches its own.
        let third = merge(&mut pc, Some(second.file), ACCOUNT, 300, BTreeMap::new);
        assert!(third.changed_local);
        assert_eq!(pc.prefs.ignored_apps.len(), 2);
        assert!(pc.prefs.ignored_apps[0].matches("Photoshop", "windows"));
        assert!(!pc.prefs.ignored_apps[1].matches("com.adobe.photoshop", "windows"));
        assert!(pc.prefs.ignored_apps[1].matches("com.adobe.photoshop", "macos"));

        // Removing one later on the PC removes it everywhere.
        let old = pc.clone();
        pc.prefs.ignored_apps.retain(|i| i.platform != "windows");
        stamp_changes(&old, &mut pc);
        let fourth = merge(&mut pc, Some(third.file), ACCOUNT, 400, BTreeMap::new);
        let fifth = merge(&mut mac, Some(fourth.file), ACCOUNT, 500, BTreeMap::new);
        assert!(fifth.changed_local);
        assert_eq!(mac.prefs.ignored_apps, vec![ignored("com.adobe.photoshop", "macos")]);
    }

    const ACCOUNT: Scope = Scope { account: true, joining: false };
    const JOINING: Scope = Scope { account: true, joining: true };

    #[test]
    fn dock_icon_is_local_even_when_two_macs_sync() {
        for scope in [ACCOUNT, Scope { account: false, joining: false }] {
            let mut first = Stored::default();
            let old = first.clone();
            first.prefs.hide_dock_icon = true;
            stamp_changes(&old, &mut first);
            assert_eq!(first.prefs.sync_stamps, old.prefs.sync_stamps);

            let shared = merge(&mut first, None, scope, 100, BTreeMap::new).file;
            assert!(!serde_json::to_string(&shared).unwrap().contains("hideDockIcon"));
            let mut second = Stored::default();
            let joined = merge(&mut second, Some(shared), scope, 200, BTreeMap::new);
            assert!(!second.prefs.hide_dock_icon);
            merge(&mut first, Some(joined.file), scope, 300, BTreeMap::new);
            assert!(first.prefs.hide_dock_icon);
        }
    }

    /// A change made in the settings window, as save_settings records it.
    fn edit(s: &mut Stored, change: impl FnOnce(&mut Stored)) {
        let old = s.clone();
        change(s);
        std::thread::sleep(std::time::Duration::from_millis(2));
        stamp_changes(&old, s);
    }

    #[test]
    fn joining_an_account_merges_words_and_takes_its_voice_choices() {
        let mut pc = Stored::default();
        edit(&mut pc, |s| s.settings = serde_json::json!({ "dictionary": ["Tauri"], "sttProvider": "groq", "style": "casual" }));
        let first = merge(&mut pc, None, JOINING, now_ms(), BTreeMap::new);
        assert!(first.changed_file);
        assert_eq!(first.file.voice.items.get("style"), Some(&serde_json::json!("casual")));

        // The Mac changed its own settings later, before signing in.
        let mut mac = Stored::default();
        edit(&mut mac, |s| s.settings = serde_json::json!({ "dictionary": ["Okonkwo"], "sttProvider": "local", "style": "polished" }));
        let out = merge(&mut mac, Some(first.file), JOINING, now_ms(), BTreeMap::new);
        assert_eq!(dictionary_of(&mac), vec!["Tauri".to_string(), "Okonkwo".to_string()]);
        assert_eq!(mac.settings["sttProvider"], "groq");
        assert_eq!(mac.settings["style"], "casual");
        assert!(out.changed_local && out.changed_file);

        // After that, the newer side wins as usual.
        let out = merge(&mut pc, Some(out.file), ACCOUNT, now_ms(), BTreeMap::new);
        assert_eq!(dictionary_of(&pc), dictionary_of(&mac));
        assert!(!out.changed_file);
        edit(&mut pc, |s| s.settings["style"] = serde_json::json!("verbatim"));
        let out = merge(&mut pc, Some(out.file), ACCOUNT, now_ms(), BTreeMap::new);
        merge(&mut mac, Some(out.file), ACCOUNT, now_ms(), BTreeMap::new);
        assert_eq!(mac.settings["style"], "verbatim");
    }

    #[test]
    fn api_keys_follow_the_account_switch() {
        let pc_keys = keys(&[("groq", "gsk_pc"), ("openai", "sk-pc")]);
        let mut pc = Stored::default();
        let out = merge(&mut pc, None, JOINING, now_ms(), || pc_keys.clone());
        assert!(out.file.keys.items.keys.is_empty(), "keys stay home until the switch is on");

        edit(&mut pc, |s| s.prefs.sync_keys = true);
        let out = merge(&mut pc, Some(out.file), ACCOUNT, now_ms(), || pc_keys.clone());
        assert_eq!(out.file.keys.items, KeySet { on: true, keys: pc_keys.clone() });

        // A new Mac signs in: it gets the PC's keys and the switch, and keeps its own Gemini key.
        let mut mac = Stored::default();
        let mac_keys = keys(&[("groq", "gsk_old"), ("gemini", "mock-gemini-value")]);
        let out = merge(&mut mac, Some(out.file), JOINING, now_ms(), || mac_keys.clone());
        assert!(mac.prefs.sync_keys);
        assert_eq!(out.keys_in, pc_keys);
        assert_eq!(out.file.keys.items.keys.len(), 3);

        // The PC picks up the Mac's Gemini key.
        let out = merge(&mut pc, Some(out.file), ACCOUNT, now_ms(), || pc_keys.clone());
        assert_eq!(out.keys_in, keys(&[("gemini", "mock-gemini-value")]));

        // Turning it off on the Mac clears the account's keys and turns it off on the PC.
        edit(&mut mac, |s| s.prefs.sync_keys = false);
        let out = merge(&mut mac, Some(out.file), ACCOUNT, now_ms(), || keys(&[("groq", "gsk_pc")]));
        assert_eq!(out.file.keys.items, KeySet::default());
        let out = merge(&mut pc, Some(out.file), ACCOUNT, now_ms(), || pc_keys.clone());
        assert!(!pc.prefs.sync_keys && out.changed_local && out.keys_in.is_empty());
    }

    #[test]
    fn each_computer_keeps_its_own_on_device_choice() {
        let voice = |pairs: &[(&str, &str)]| -> Map<String, Value> { pairs.iter().map(|(k, v)| (k.to_string(), serde_json::json!(v))).collect() };
        let groq = voice(&[("cleanupProvider", "groq"), ("cleanupModel", "openai/gpt-oss-20b")]);
        let apple = voice(&[("cleanupProvider", "apple"), ("cleanupModel", "on-device")]);
        let offline = voice(&[("cleanupProvider", "local"), ("cleanupModel", "qwen3.5-2b")]);
        // A PC picking offline cleanup is a choice to share; a Mac dropping it is a repair.
        assert!(voice_changed(&groq, &offline, false));
        assert!(!voice_changed(&offline, &groq, true));
        // Nor does a Mac that was sent a change of offline model.
        let gemma = voice(&[("cleanupProvider", "local"), ("cleanupModel", "gemma-4-e4b")]);
        assert!(!voice_changed(&offline, &gemma, true) && voice_changed(&offline, &gemma, false));
        // And the other way round for Apple Intelligence.
        assert!(voice_changed(&groq, &apple, true));
        assert!(!voice_changed(&apple, &groq, false));
        // Offline speech to text works on both.
        assert!(voice_changed(&voice(&[("sttProvider", "groq")]), &voice(&[("sttProvider", "local")]), true));
        assert!(platform_only("cleanupProvider", Some(&serde_json::json!("local")), true));
        assert!(!platform_only("sttProvider", Some(&serde_json::json!("local")), true));
    }

    #[test]
    fn the_folder_never_carries_voice_or_keys() {
        let mut pc = Stored::default();
        pc.prefs.sync_keys = true;
        edit(&mut pc, |s| s.settings = serde_json::json!({ "dictionary": ["Tauri"], "style": "casual" }));
        let out = merge(&mut pc, None, Scope { account: false, joining: false }, now_ms(), || panic!("keys read for the folder"));
        assert!(out.file.voice.items.is_empty() && out.file.keys.items.keys.is_empty());
        assert_eq!(out.file.dictionary.items, vec!["Tauri".to_string()]);
    }
}
