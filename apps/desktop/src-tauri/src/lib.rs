//! CommaBird desktop: press a hotkey anywhere, talk, and clean text lands at your
//! cursor. Tap the hotkey to start and tap again to finish, or hold it down
//! and let go when you're done.

mod account;
mod apple_ai;
mod apppick;
mod apps;
mod audio;
mod calendar;
mod calevent;
mod callask;
mod callaudio;
mod callcard;
mod calldetect;
mod calllines;
mod calllive;
mod calleval;
mod callturn;
mod echo;
#[cfg(target_os = "macos")]
mod axmac;
mod cliptx;
mod config;
mod context;
mod destination;
mod diag;
#[cfg(target_os = "macos")]
mod dock;
mod diagnostics;
mod dsp;
mod edits;
mod engine;
mod files;
mod games;
mod frontapp;
mod hearing;
mod history;
mod ignore;
mod dictaudio;
mod dictation;
mod keylogic;
mod learn;
mod llm;
mod mcp;
mod meeting;
mod natural;
mod outmute;
mod keys;
mod local;
mod paste;
mod pill;
mod pipeline;
mod ratelimit;
mod singlekey;
mod spot;
mod sync;
mod sysaudio;
mod textflow;
mod trayglyph;
#[cfg(target_os = "linux")]
mod x11;
#[cfg(target_os = "linux")]
mod x11clip;
#[cfg(all(test, target_os = "linux"))]
mod x11_test;

use config::{NativeConfig, Prefs, Stored};
use history::Entry;
use dictation::{cancel, hearing_check, on_chord, on_hotkey, on_main_key, paste_missed, toggle, Phase};
use parking_lot::Mutex;
use serde::Serialize;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};

pub struct Core {
    phase: Mutex<Phase>,
    stored: Mutex<Stored>,
    history: Mutex<Vec<Entry>>,
    settings_path: PathBuf,
    history_path: PathBuf,
    /// Where the last few dictations keep their audio (dictaudio.rs).
    dictations_dir: PathBuf,
    /// When the hotkey went down, and whether that press started a recording.
    press: Mutex<Option<(Instant, bool)>>,
    hotkey: Mutex<Option<Shortcut>>,
    escape: Shortcut,
    hotkey_paused: AtomicBool,
    /// Microphone opened by the settings screen to show a live level.
    mic_test: Mutex<Option<audio::Recording>>,
    /// True when the hotkey is a single key watched by the keyboard hook.
    single_key: Mutex<bool>,
    /// The combo hotkey with Shift added, for command mode.
    command_hotkey: Mutex<Option<Shortcut>>,
    transcripts: Arc<files::Store>,
    meeting: Mutex<Option<meeting::Meeting>>,
    /// Where recorded calls keep their audio, a folder per call.
    calls_dir: PathBuf,
    /// The call app the recording follows (Discord, Zoom…): its name goes
    /// in the title, and the recording stops once it lets go of the mic.
    call_app: Mutex<Option<String>>,
    /// The last sync problem, shown in Settings.
    sync_error: Mutex<Option<String>>,
    /// The computer's sound, muted for the dictation under way
    /// ("Mute while dictating"), to put back when it stops.
    silenced: Mutex<Option<outmute::Silenced>>,
    /// Where that mute is remembered until it's put back (outmute.rs).
    mute_marker: PathBuf,
}

type Shared = Arc<Core>;

/// The app, for the few places called from deep inside (a paste nobody read).
static APP: std::sync::OnceLock<AppHandle> = std::sync::OnceLock::new();

/// The spelling the pill is offering to add (learn.rs), so only that word
/// can be added from it.
static LEARN_OFFER: parking_lot::Mutex<Option<String>> = parking_lot::Mutex::new(None);

/// The pill's Add (or No thanks) on a spelling it offered.
#[tauri::command]
fn learn_answer(app: AppHandle, word: String, add: bool) {
    let offered = LEARN_OFFER.lock().take();
    if add && offered.as_deref() == Some(word.as_str()) {
        // The window adds it like any word typed in, so it syncs and goes
        // into the prompts the same way.
        let _ = app.emit_to("main", "learn:add", word.clone());
        pill::show(&app, "hint", Some(format!("Added {word} to your words")), false);
        pill::hide_after(&app, Duration::from_millis(1600));
    } else {
        pill::hide_after(&app, Duration::ZERO);
    }
    diag::log(&format!("learn: offer {}", if add { "taken" } else { "turned down" }));
}

/// Keeps a dictation's audio (the last few are kept) so History can play it
/// back or send it through again.
fn keep_audio(core: &Shared, prefs: &config::Prefs, entry: &mut Entry, wav: &[u8]) {
    if !prefs.keep_dictation_audio || wav.is_empty() || !core.stored.lock().prefs.keep_dictation_audio {
        return;
    }
    entry.has_audio = Some(true);
    let (core, id, wav) = (core.clone(), entry.id.clone(), wav.to_vec());
    std::thread::spawn(move || {
        // Serialize with preference changes and the clear on opt-out.
        // A delayed writer must never bring a deleted recording back.
        let current = core.stored.lock();
        if !current.prefs.keep_dictation_audio {
            return;
        }
        if let Err(e) = dictaudio::save(&core.dictations_dir, &id, &wav, dictaudio::KEEP) {
            diag::log(&format!("couldn't keep the dictation's audio: {e}"));
        }
    });
}

/// History as the page shows it: which entries still have their audio.
fn history_for_page(core: &Shared) -> Vec<Entry> {
    let have = dictaudio::available(&core.dictations_dir);
    let mut h = core.history.lock().clone();
    for e in h.iter_mut() {
        e.has_audio = have.contains(&e.id).then_some(true);
    }
    h
}

fn record(app: &AppHandle, core: &Shared, entry: Entry) {
    let mut h = core.history.lock();
    h.insert(0, entry.clone());
    h.truncate(500);
    save_history(core, &h);
    drop(h);
    let _ = app.emit("history", entry);
}

enum HistoryJob {
    Save(PathBuf, Vec<Entry>),
    Flush(std::sync::mpsc::Sender<()>),
}

/// Writes History on its own thread, so a dictation never waits for the disk
/// (or a virus scanner looking at the file) before the next one can start.
static HISTORY_WRITER: std::sync::OnceLock<Mutex<std::sync::mpsc::Sender<HistoryJob>>> = std::sync::OnceLock::new();

fn history_writer() -> &'static Mutex<std::sync::mpsc::Sender<HistoryJob>> {
    HISTORY_WRITER.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<HistoryJob>();
        let spawned = std::thread::Builder::new().name("commabird-history".into()).spawn(move || {
            while let Ok(job) = rx.recv() {
                let mut latest: Option<(PathBuf, Vec<Entry>)> = None;
                let mut waiting = Vec::new();
                let mut take = |job: HistoryJob| match job {
                    HistoryJob::Save(p, e) => latest = Some((p, e)),
                    HistoryJob::Flush(done) => waiting.push(done),
                };
                take(job);
                // Only the newest copy matters: skip the ones it replaces.
                while let Ok(job) = rx.try_recv() {
                    take(job);
                }
                if let Some((path, entries)) = latest {
                    if let Err(e) = history::save(&path, &entries) {
                        diag::log(&format!("couldn't save History: {e}"));
                    }
                }
                for done in waiting {
                    let _ = done.send(());
                }
            }
        });
        if let Err(e) = spawned {
            diag::log(&format!("couldn't start the History writer: {e}"));
        }
        Mutex::new(tx)
    })
}

/// Saves History soon, in the background. Called with the History lock
/// held, so copies reach the writer in the order they were made.
fn save_history(core: &Shared, entries: &[Entry]) {
    let job = HistoryJob::Save(core.history_path.clone(), entries.to_vec());
    if let Err(std::sync::mpsc::SendError(HistoryJob::Save(path, entries))) = history_writer().lock().send(job) {
        let _ = history::save(&path, &entries);
    }
}

/// Waits (a few seconds at most) until every History save asked for is on disk.
fn flush_history() {
    let (done, wait) = std::sync::mpsc::channel();
    if history_writer().lock().send(HistoryJob::Flush(done)).is_ok() {
        let _ = wait.recv_timeout(Duration::from_secs(3));
    }
}

fn register_hotkey(app: &AppHandle, core: &Shared, accel: &str) -> Result<(), String> {
    if !accel.contains('+') && singlekey::vk_for(accel).is_some() {
        if !cfg!(any(windows, target_os = "macos", target_os = "linux")) {
            return Err("Single-key hotkeys aren't supported on this system. Use a combo.".into());
        }
        // Linux: the keyboard can only be watched through an X server.
        #[cfg(target_os = "linux")]
        if !x11::available() {
            return Err("Single-key hotkeys need an X11 session (Wayland can't share the keyboard). Use a combo.".into());
        }
        // macOS only lets apps watch the keyboard once allowed under Accessibility.
        if !paste::accessibility_ok(true) {
            log::info!("waiting for Accessibility before the single-key hotkey works");
        }
        if let Some(old) = core.hotkey.lock().take() {
            let _ = app.global_shortcut().unregister(old);
        }
        if let Some(old) = core.command_hotkey.lock().take() {
            let _ = app.global_shortcut().unregister(old);
        }
        singlekey::set_target(Some(accel))?;
        *core.single_key.lock() = true;
        return Ok(());
    }
    let sc: Shortcut = accel.parse().map_err(|_| format!("\"{accel}\" isn't a hotkey CommaBird understands."))?;
    let gs = app.global_shortcut();
    let old = core.hotkey.lock().take();
    if let Some(old) = old {
        let _ = gs.unregister(old);
    }
    if let Some(old) = core.command_hotkey.lock().take() {
        let _ = gs.unregister(old);
    }
    match gs.register(sc) {
        Ok(()) => {
            *core.hotkey.lock() = Some(sc);
            // Shift + the combo starts command mode. Best effort: another app may own it.
            if !accel.to_lowercase().contains("shift") {
                if let Ok(cmd) = format!("Shift+{accel}").parse::<Shortcut>() {
                    if gs.register(cmd).is_ok() {
                        *core.command_hotkey.lock() = Some(cmd);
                    }
                }
            }
            let _ = singlekey::set_target(None);
            *core.single_key.lock() = false;
            Ok(())
        }
        Err(e) => {
            if let Some(old) = old {
                if gs.register(old).is_ok() {
                    *core.hotkey.lock() = Some(old);
                }
            }
            log::warn!("hotkey {accel}: {e}");
            Err(format!("{accel} is already used by another app. Pick a different hotkey."))
        }
    }
}

// ---- windows ---------------------------------------------------------------

fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        let _ = app.emit_to("main", "main:shown", true);
    }
}

// A running app can be opened again by Finder or Spotlight. macOS can
// promote an accessory back to a regular app during that handoff.
fn reopen_main(app: &AppHandle) {
    show_main(app);
    #[cfg(target_os = "macos")]
    if let Some(core) = app.try_state::<Shared>() {
        let hidden = core.stored.lock().prefs.hide_dock_icon;
        if hidden {
            apply_dock_icon(app, true);
        }
    }
}

#[cfg(target_os = "macos")]
fn apply_dock_icon(app: &AppHandle, hidden: bool) {
    if let Err(e) = dock::apply(app, hidden) {
        diag::log(&format!("dock icon: couldn't change it: {e}"));
    }
}

// ---- commands --------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Bootstrap {
    chunk_apis: &'static [&'static str],
    settings: serde_json::Value,
    prefs: Prefs,
    onboarded: bool,
    keys: HashMap<String, String>,
    mics: Vec<String>,
    default_mic: Option<String>,
    history: Vec<Entry>,
    version: String,
    hotkey_error: Option<String>,
}

const PROVIDER_IDS: [&str; 5] = ["groq", "openai", "gemini", "deepgram", "openrouter"];

fn key_map() -> HashMap<String, String> {
    PROVIDER_IDS
        .iter()
        .filter_map(|id| keys::get(id).map(|k| (id.to_string(), keys::mask(&k))))
        .collect()
}

#[tauri::command]
fn bootstrap(app: AppHandle, core: State<'_, Shared>) -> Bootstrap {
    let s = core.stored.lock().clone();
    let hotkey_error = if core.hotkey.lock().is_none() && !*core.single_key.lock() {
        Some(format!("{} is taken by another app. Pick a different hotkey.", s.prefs.hotkey))
    } else {
        None
    };
    Bootstrap {
        chunk_apis: pipeline::CHUNK_APIS,
        settings: s.settings,
        prefs: s.prefs,
        onboarded: s.onboarded && s.setup_version >= config::SETUP_VERSION,
        keys: key_map(),
        mics: audio::list_inputs(),
        default_mic: audio::default_input(),
        history: history_for_page(core.inner()),
        version: app.package_info().version.to_string(),
        hotkey_error,
    }
}

#[tauri::command]
fn save_settings(
    app: AppHandle,
    core: State<'_, Shared>,
    settings: serde_json::Value,
    config: NativeConfig,
    prefs: Prefs,
) -> Result<(), String> {
    let current_hotkey = core.stored.lock().prefs.hotkey.clone();
    let needs_register = prefs.hotkey != current_hotkey || (core.hotkey.lock().is_none() && !*core.single_key.lock());
    let mut hotkey_err = None;
    if needs_register {
        if let Err(e) = register_hotkey(&app, &core, &prefs.hotkey) {
            hotkey_err = Some(e);
        }
    }
    let mut s = core.stored.lock();
    let old = s.clone();
    s.settings = settings;
    s.config = config;
    let keep = s.prefs.hotkey.clone();
    s.prefs = prefs;
    if hotkey_err.is_some() {
        s.prefs.hotkey = keep;
    }
    // Sync times are kept here, not by the window.
    sync::stamp_changes(&old, &mut s);
    let folder_changed = old.prefs.sync_folder != s.prefs.sync_folder;
    let sync_on = !s.prefs.sync_folder.is_empty();
    config::save(&core.settings_path, &s).map_err(|e| format!("Couldn't save settings: {e}"))?;
    let game_mode = s.prefs.game_mode.clone();
    if old.prefs.ignored_apps != s.prefs.ignored_apps {
        let list = s.prefs.ignored_apps.clone();
        std::thread::spawn(move || apppick::save_icons(&list));
    }
    if old.prefs.keep_dictation_audio && !s.prefs.keep_dictation_audio {
        dictaudio::clear(&core.dictations_dir);
    }
    #[cfg(target_os = "macos")]
    let dock_icon = (old.prefs.hide_dock_icon != s.prefs.hide_dock_icon).then_some(s.prefs.hide_dock_icon);
    drop(s);
    apply_game_mode(&app, &game_mode);
    #[cfg(target_os = "macos")]
    if let Some(hide) = dock_icon {
        apply_dock_icon(&app, hide);
    }
    let stamps_changed = old.prefs.sync_stamps != core.stored.lock().prefs.sync_stamps;
    if account::current().is_some() {
        if stamps_changed {
            spawn_account_sync(&app, core.inner());
        }
    } else if sync_on && (folder_changed || stamps_changed) {
        let (app, core) = (app.clone(), core.inner().clone());
        std::thread::spawn(move || run_sync(&app, &core));
    }
    match hotkey_err {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// Keeps where the pill or the call card was dragged to (none: back to its
/// default spot).
fn save_window_spot(app: &AppHandle, window: &str, spot: Option<config::ScreenSpot>) {
    let core = app.state::<Shared>();
    let mut s = core.stored.lock();
    match window {
        "pill" => s.pill_spot = spot,
        "callcard" => s.callcard_spot = spot,
        _ => return,
    }
    if let Err(e) = config::save(&core.settings_path, &s) {
        diag::log(&format!("{window} spot: couldn't save settings: {e}"));
    }
}

#[tauri::command]
fn prepare_voice_detector(app: AppHandle) {
    local::fetch_vad(app);
}

#[tauri::command]
fn set_onboarded(core: State<'_, Shared>, value: bool) -> Result<(), String> {
    let mut s = core.stored.lock();
    s.onboarded = value;
    if value {
        s.setup_version = config::SETUP_VERSION;
    }
    config::save(&core.settings_path, &s).map_err(|e| e.to_string())
}

#[tauri::command]
fn save_key(app: AppHandle, core: State<'_, Shared>, provider: String, key: String) -> Result<String, String> {
    keys::set(&provider, &key)?;
    keys_changed_here(&app, core.inner());
    Ok(keys::mask(key.trim()))
}

#[tauri::command]
fn delete_key(app: AppHandle, core: State<'_, Shared>, provider: String) {
    keys::delete(&provider);
    keys_changed_here(&app, core.inner());
}

/// A key was added or removed here: share it when the account carries keys.
fn keys_changed_here(app: &AppHandle, core: &Shared) {
    if account::current().is_none() {
        return;
    }
    let mut s = core.stored.lock();
    if !s.prefs.sync_keys {
        return;
    }
    s.prefs.sync_stamps.keys = sync::now_ms();
    let _ = config::save(&core.settings_path, &s);
    drop(s);
    spawn_account_sync(app, core);
}

#[tauri::command]
async fn test_key(provider: String, api: String, base_url: String, key: Option<String>) -> Result<(), String> {
    let key = match key {
        Some(k) => k,
        None => keys::get(&provider).unwrap_or_default(),
    };
    pipeline::test_key(&provider, &api, &base_url, &key).await
}

#[tauri::command]
fn toggle_dictation(app: AppHandle, core: State<'_, Shared>) {
    toggle(&app, core.inner());
}

/// CommaBird's own window saw its single-key hotkey (see singlekey::from_window).
#[tauri::command]
fn window_key(code: String, down: bool) {
    singlekey::from_window(&code, down);
}

/// Apps on this computer, so the hotkey picker can name what a key clashes with.
#[tauri::command]
async fn present_apps() -> Vec<String> {
    tauri::async_runtime::spawn_blocking(apps::present).await.unwrap_or_default()
}

/// Apps with a window open, with their icons, for the ignore list.
#[tauri::command]
async fn running_apps() -> Vec<apppick::AppInfo> {
    tauri::async_runtime::spawn_blocking(apppick::running).await.unwrap_or_default()
}

/// Icons for apps on the ignore list (this computer's), by app id.
#[tauri::command]
async fn app_icons(apps: Vec<config::IgnoredApp>) -> HashMap<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        apps.iter()
            .filter(|a| a.platform == ignore::platform())
            .filter_map(|a| apppick::icon_for(&a.app, &a.path).map(|i| (a.app.clone(), i)))
            .collect()
    })
    .await
    .unwrap_or_default()
}

/// "Pick a window": a frame follows the mouse; a click (or switching apps)
/// picks an app, which arrives as `picker:picked`.
#[tauri::command]
async fn pick_window_start(app: AppHandle, core: State<'_, Shared>) -> Result<(), String> {
    let core = core.inner().clone();
    // Esc cancels the pick, from any app.
    let _ = app.global_shortcut().register(core.escape);
    let list = core.clone();
    let (app2, end) = (app.clone(), core.clone());
    apppick::start(app, move || list.stored.lock().prefs.ignored_apps.clone(), move || {
        // A dictation started meanwhile still wants Esc.
        if !matches!(*end.phase.lock(), Phase::Recording { .. }) {
            let _ = app2.global_shortcut().unregister(end.escape);
        }
    })
    .await
}

#[tauri::command]
fn pick_window_cancel() {
    apppick::cancel();
}

#[tauri::command]
fn pick_window_click() {
    apppick::clicked();
}

#[tauri::command]
fn pause_hotkey(core: State<'_, Shared>, paused: bool) {
    core.hotkey_paused.store(paused, Ordering::Relaxed);
    singlekey::set_paused(paused);
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Mics {
    devices: Vec<String>,
    default: Option<String>,
}

#[tauri::command]
fn list_mics() -> Mics {
    Mics { devices: audio::list_inputs(), default: audio::default_input() }
}

/// Opens a microphone and streams its level to the UI as `mic:level` events
/// until `mic_test_stop` (or another `mic_test_start`) is called.
#[tauri::command]
fn mic_test_start(app: AppHandle, core: State<'_, Shared>, mic: String) -> Result<(), String> {
    if let Some(old) = core.mic_test.lock().take() {
        std::thread::spawn(move || drop(old.finish()));
    }
    if matches!(*core.phase.lock(), Phase::Recording { .. }) {
        return Err("Finish your dictation first.".into());
    }
    let rec = audio::Recording::level_only(&mic)?;
    let id = rec.id();
    *core.mic_test.lock() = Some(rec);
    let core = core.inner().clone();
    std::thread::spawn(move || loop {
        let level = match &*core.mic_test.lock() {
            Some(r) if r.id() == id => r.level(),
            _ => break,
        };
        let _ = app.emit("mic:level", level);
        std::thread::sleep(Duration::from_millis(40));
    });
    Ok(())
}

#[tauri::command]
fn mic_test_stop(core: State<'_, Shared>) {
    if let Some(rec) = core.mic_test.lock().take() {
        std::thread::spawn(move || drop(rec.finish()));
    }
}

#[tauri::command]
fn copy_text(text: String) -> Result<(), String> {
    paste::copy(&text)
}

/// The user corrected a dictation in History.
#[tauri::command]
fn history_update(core: State<'_, Shared>, id: String, text: String) -> Result<(), String> {
    let mut h = core.history.lock();
    if let Some(e) = h.iter_mut().find(|e| e.id == id) {
        e.words = text.split_whitespace().count();
        e.text = text;
    }
    save_history(&core, &h);
    Ok(())
}

#[tauri::command]
fn history_delete(core: State<'_, Shared>, id: String) {
    let mut h = core.history.lock();
    h.retain(|e| e.id != id);
    save_history(&core, &h);
    dictaudio::remove(&core.dictations_dir, &id);
}

#[tauri::command]
fn history_clear(core: State<'_, Shared>) {
    let mut h = core.history.lock();
    h.clear();
    save_history(&core, &h);
    dictaudio::clear(&core.dictations_dir);
}

/// A kept dictation's audio for the page to play: 16 kHz mono 16-bit samples.
#[tauri::command]
async fn dictation_audio(core: State<'_, Shared>, id: String) -> Result<tauri::ipc::Response, String> {
    let dir = core.dictations_dir.clone();
    let bytes = tauri::async_runtime::spawn_blocking(move || dictaudio::read(&dir, &id).map(|w| dictaudio::pcm_bytes(&w)))
        .await
        .map_err(|e| e.to_string())?
        .ok_or("This dictation's audio is no longer kept.")?;
    Ok(tauri::ipc::Response::new(bytes))
}

/// Try again: sends a kept dictation through speech to text and cleanup
/// once more, with today's settings and the style it was made with, and
/// puts the result in its History entry (and on the clipboard). Nothing is
/// typed into any app.
#[tauri::command]
async fn dictation_retry(core: State<'_, Shared>, id: String) -> Result<Entry, String> {
    dictation::retry(core.inner().clone(), id).await
}

/// `CommaBird --commabird-sysaudio-test <seconds> <out.wav>`: records the computer's
/// sound the way a call does, saves it, and writes how loud each second was
/// to <out.wav>.txt (the outputs it heard are in the dictation log).
fn sysaudio_test(args: &[String]) -> ! {
    let secs: u64 = args.first().and_then(|s| s.parse().ok()).unwrap_or(10);
    let out = std::path::PathBuf::from(args.get(1).cloned().unwrap_or_else(|| "sysaudio-test.wav".into()));
    let mut report = String::new();
    // Optional output names after the file: a quiet tone plays on each in
    // turn (2 s, a second apart, from second 2), to see which outputs are heard.
    let tones: Vec<String> = args.iter().skip(2).cloned().collect();
    match sysaudio::SystemAudio::start() {
        Err(e) => report.push_str(&format!("start failed: {e}\n")),
        Ok(rec) => {
            let player = std::thread::spawn(move || {
                let mut said = String::new();
                for (i, hint) in tones.iter().enumerate() {
                    std::thread::sleep(Duration::from_secs(if i == 0 { 2 } else { 1 }));
                    said.push_str(&format!("tone {} on \"{hint}\": {}\n", i + 1, play_tone(hint, 2.0).unwrap_or_else(|e| e)));
                }
                said
            });
            let mut all: Vec<f32> = Vec::new();
            for second in 0..secs {
                std::thread::sleep(Duration::from_secs(1));
                let chunk = rec.take();
                let peak = chunk.iter().fold(0f32, |m, v| m.max(v.abs()));
                report.push_str(&format!("second {:>3}: {:>6} samples, rms {:.5}, peak {:.4}\n", second + 1, chunk.len(), callaudio::rms(&chunk), peak));
                all.extend(chunk);
            }
            all.extend(rec.finish());
            report.push_str(&player.join().unwrap_or_default());
            let peak = all.iter().fold(0f32, |m, v| m.max(v.abs()));
            report.push_str(&format!(
                "total: {} samples ({:.2} s at 16 kHz), rms {:.5}, peak {:.4}\n",
                all.len(),
                all.len() as f64 / 16_000.0,
                callaudio::rms(&all),
                peak
            ));
            match callaudio::WavWriter::create(&out, 16_000) {
                Ok(mut w) => {
                    let _ = w.write(&all);
                    let _ = w.finish();
                }
                Err(e) => report.push_str(&format!("couldn't save {}: {e}\n", out.display())),
            }
        }
    }
    let mut txt = out.clone().into_os_string();
    txt.push(".txt");
    let _ = std::fs::write(&txt, report);
    std::process::exit(0)
}

/// Plays a quiet 440 Hz tone for `secs` on the first output whose name
/// contains `hint`; says which output it was.
fn play_tone(hint: &str, secs: f32) -> Result<String, String> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    let hint_l = hint.to_lowercase();
    let host = cpal::default_host();
    let dev = host
        .output_devices()
        .map_err(|e| e.to_string())?
        .find(|d| d.name().map(|n| n.to_lowercase().contains(&hint_l)).unwrap_or(false))
        .ok_or_else(|| "no output with that name".to_string())?;
    let name = dev.name().unwrap_or_default();
    let cfg = dev.default_output_config().map_err(|e| e.to_string())?;
    let (rate, ch) = (cfg.sample_rate().0 as f32, cfg.channels() as usize);
    let mut t = 0f32;
    let mut next = move || {
        t += 1.0 / rate;
        (t * 440.0 * std::f32::consts::TAU).sin() * 0.05
    };
    let err = |e: cpal::StreamError| log::warn!("tone: {e}");
    let stream = match cfg.sample_format() {
        cpal::SampleFormat::F32 => dev.build_output_stream(
            &cfg.into(),
            move |out: &mut [f32], _| out.chunks_mut(ch).for_each(|f| f.fill(next())),
            err,
            None,
        ),
        cpal::SampleFormat::I16 => dev.build_output_stream(
            &cfg.into(),
            move |out: &mut [i16], _| out.chunks_mut(ch).for_each(|f| f.fill((next() * 32767.0) as i16)),
            err,
            None,
        ),
        f => return Err(format!("{name}: sample format {f:?} not handled")),
    }
    .map_err(|e| format!("{name}: {e}"))?;
    stream.play().map_err(|e| format!("{name}: {e}"))?;
    std::thread::sleep(Duration::from_secs_f32(secs));
    drop(stream);
    Ok(format!("played on {name}"))
}

/// `--commabird-screen-probe [rounds]`: reads the screen every two seconds and
/// writes what it found to the decision log and stdout (the app, where the
/// cursor is, how much text is before it, or why nothing was read; never the
/// text itself), to check screen reading in an app without dictating. On a
/// Mac, start it with `open -n "CommaBird Source.app" --args --commabird-screen-probe` so
/// macOS lets it use CommaBird's Accessibility permission.
fn screen_probe(args: &[String]) -> ! {
    let rounds = args.first().and_then(|n| n.parse().ok()).unwrap_or(5usize);
    for i in 1..=rounds {
        let app = frontapp::current().map(|a| a.id).unwrap_or_else(|| "unknown app".into());
        let found = match context::read(context::FIT_LOOK, Duration::from_millis(1500)) {
            Some((text, true)) => {
                format!("cursor at {}, {} chars before it", context::spot(Some(&text)).name(), text.chars().count())
            }
            Some((text, false)) => format!("{} chars of text, no cursor given", text.chars().count()),
            None => format!("unreadable ({})", context::last_miss()),
        };
        let line = format!("screen probe {i}/{rounds}: {app}: {found}");
        diag::log(&line);
        println!("{line}");
        if i < rounds {
            std::thread::sleep(Duration::from_secs(2));
        }
    }
    std::process::exit(0)
}

fn sync_now_ms() -> i64 {
    sync::now_ms()
}

/// The local time zone's minutes ahead of UTC at `ms` (for dates the MCP
/// server writes; the window gets its own from the webview).
fn local_offset_min(ms: i64) -> i32 {
    #[cfg(unix)]
    {
        let t = (ms / 1000) as libc::time_t;
        // SAFETY: localtime_r only writes the tm it's given.
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        if unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
            return 0;
        }
        (tm.tm_gmtoff / 60) as i32
    }
    #[cfg(windows)]
    {
        let _ = ms;
        use windows::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
        let mut tz = TIME_ZONE_INFORMATION::default();
        // 1: standard time now, 2: daylight time now.
        let now = unsafe { GetTimeZoneInformation(&mut tz) };
        let extra = match now {
            1 => tz.StandardBias,
            2 => tz.DaylightBias,
            _ => 0,
        };
        -(tz.Bias + extra)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = ms;
        0
    }
}

/// Which AI apps are on this computer and whether they start CommaBird.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct AiTool {
    id: &'static str,
    name: &'static str,
    installed: bool,
    added: bool,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct AiTools {
    apps: Vec<AiTool>,
    /// The program AI apps start, for setting one up by hand.
    command: String,
}

#[tauri::command]
fn ai_tools_status() -> AiTools {
    let apps = mcp::targets()
        .into_iter()
        .map(|t| AiTool {
            id: t.id,
            name: t.name,
            installed: !t.files.is_empty(),
            added: !t.files.is_empty() && t.files.iter().all(|f| std::fs::read_to_string(f).is_ok_and(|s| mcp::has_server(&s))),
        })
        .collect();
    AiTools { apps, command: mcp::command().map(|p| p.display().to_string()).unwrap_or_default() }
}

/// Adds CommaBird to (or, with `remove`, takes it out of) an AI app's config.
#[tauri::command]
fn ai_tools_set(id: String, remove: bool) -> Result<(), String> {
    let target = mcp::targets().into_iter().find(|t| t.id == id).ok_or("That app isn't one CommaBird knows.")?;
    if target.files.is_empty() {
        return Err(format!("{} isn't installed on this computer.", target.name));
    }
    let command = mcp::command().ok_or("CommaBird couldn't find its own program.")?.display().to_string();
    for file in &target.files {
        let existing = match std::fs::read_to_string(file) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("Couldn't read {}: {e}", file.display())),
        };
        let next = if remove {
            match mcp::without_server(&existing) {
                Ok(Some(next)) => next,
                Ok(None) => continue,
                Err(why) => return Err(format!("{} {why}, so CommaBird left it alone.", file.display())),
            }
        } else {
            mcp::with_server(&existing, &command).map_err(|why| format!("{} {why}, so CommaBird left it alone. Add CommaBird to it by hand.", file.display()))?
        };
        let tmp = file.with_extension("json.commabird-source-tmp");
        std::fs::write(&tmp, next).and_then(|_| std::fs::rename(&tmp, file)).map_err(|e| format!("Couldn't save {}: {e}", file.display()))?;
        diag::log(&format!("ai tools: {} CommaBird {} {}", if remove { "took" } else { "added" }, if remove { "out of" } else { "to" }, file.display()));
    }
    Ok(())
}

// ---- app -------------------------------------------------------------------

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // The offline speech engine runs as a second copy of this program.
    if engine::is_worker() {
        engine::worker_main();
    }
    let args: Vec<String> = std::env::args().collect();
    // An AI app (Claude, Cursor) asking what the user has said: answer it
    // over stdin/stdout and leave the window and hotkey to the running copy.
    let context: tauri::Context<tauri::Wry> = tauri::generate_context!();
    // Abort before opening a profile, including the headless MCP path.
    // A local config override must never select another build's data.
    assert_eq!(context.config().identifier, config::APP_ID, "Unexpected application ID");
    if args.get(1).map(String::as_str) == Some("--mcp") {
        mcp::serve(&context.config().identifier, env!("CARGO_PKG_VERSION"), sync_now_ms, local_offset_min);
        std::process::exit(0);
    }
    if args.get(1).map(String::as_str) == Some("--commabird-engine-bench") {
        engine::bench(&args[2..]);
    }
    if args.get(1).map(String::as_str) == Some("--commabird-llm-bench") {
        llm::bench(&args[2..]);
    }
    if args.get(1).map(String::as_str) == Some("--commabird-replay") {
        dictation::replay(&args[2..]);
    }
    if args.get(1).map(String::as_str) == Some("--commabird-hearing-check") {
        hearing_check(&args[2..]);
    }
    if args.get(1).map(String::as_str) == Some("--commabird-screen-probe") {
        screen_probe(&args[2..]);
    }
    if args.get(1).map(String::as_str) == Some("--commabird-call-test") {
        meeting::call_test(&args[2..]);
    }
    if args.get(1).map(String::as_str) == Some("--commabird-call-ref") {
        calleval::reference(&args[2..]);
    }
    if args.get(1).map(String::as_str) == Some("--commabird-call-eval") {
        calleval::eval(&args[2..]);
    }
    if args.get(1).map(String::as_str) == Some("--commabird-sysaudio-test") {
        sysaudio_test(&args[2..]);
    }
    let hidden = std::env::args().any(|a| a == "--hidden");
    #[cfg(target_os = "linux")]
    linux_display_fixes();

    let builder = tauri::Builder::default();
    #[cfg(target_os = "macos")]
    let builder = builder.activate_ignoring_other_apps(!hidden);
    let app = builder
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| reopen_main(app)))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    let core = app.state::<Shared>().inner().clone();
                    on_hotkey(app, &core, shortcut, event.state());
                })
                .build(),
        )
        .setup(move |app| {
            let handle = app.handle().clone();
            let cfg_dir = app.path().app_config_dir()?;
            let data_dir = app.path().app_data_dir()?;
            let settings_path = cfg_dir.join("settings.json");
            let history_path = data_dir.join("history.json");
            local::init(data_dir.join("models"));
            let stored = config::load(&settings_path);
            if stored.onboarded {
                local::fetch_vad(handle.clone());
                llm::repair();
            }
            account::init(cfg_dir.clone());
            let hist = history::load(&history_path);
            outmute::restore_left_over(&data_dir.join("muted.json"));
            let core: Shared = Arc::new(Core {
                phase: Mutex::new(Phase::Idle),
                stored: Mutex::new(stored.clone()),
                history: Mutex::new(hist),
                settings_path,
                history_path,
                dictations_dir: data_dir.join("dictations"),
                press: Mutex::new(None),
                hotkey: Mutex::new(None),
                command_hotkey: Mutex::new(None),
                escape: "Escape".parse().expect("escape shortcut"),
                hotkey_paused: AtomicBool::new(false),
                mic_test: Mutex::new(None),
                single_key: Mutex::new(false),
                transcripts: Arc::new(files::Store::load(data_dir.join("transcripts.json"))),
                meeting: Mutex::new(None),
                calls_dir: data_dir.join("calls"),
                call_app: Mutex::new(None),
                sync_error: Mutex::new(None),
                silenced: Mutex::new(None),
                mute_marker: data_dir.join("muted.json"),
            });
            app.manage(core.clone());
            let _ = APP.set(handle.clone());
            cliptx::on_missed(paste_missed);
            {
                // While the person waits for the words, say why when a
                // provider's limits hold them up (silent while recording).
                let app = handle.clone();
                let core = core.clone();
                pipeline::on_wait(move |what| {
                    diag::log(&what);
                    if matches!(*core.phase.lock(), Phase::Processing) {
                        pill::show(&app, "processing", Some(what), false);
                    }
                });
            }
            spawn_sync_loop(handle.clone(), core.clone());
            if account::configured() {
                spawn_account_loop(handle.clone(), core.clone());
            }
            games::set_mode(&stored.prefs.game_mode);
            {
                let app = handle.clone();
                games::spawn_watcher(move |_| update_tray_tip(&app));
            }
            apppick::init(data_dir.join("app-icons"));
            {
                let app = handle.clone();
                let core = core.clone();
                ignore::spawn_watcher(move || core.stored.lock().prefs.ignored_apps.clone(), move |_| update_tray_tip(&app));
            }

            {
                let app = handle.clone();
                let core = core.clone();
                let watch = core.clone();
                singlekey::install(
                    move |ev| match ev {
                        singlekey::KeyEvent::Pressed => on_main_key(&app, &core, true),
                        singlekey::KeyEvent::Released => on_main_key(&app, &core, false),
                        singlekey::KeyEvent::Chord => on_chord(&app, &core),
                        singlekey::KeyEvent::Cancel => {
                            diag::log("hotkey used for a shortcut while dictating: dictation thrown away");
                            cancel(&app, &core);
                        }
                    },
                    // A dictation a tap only just started takes the next press
                    // like a first one (held, it counts at once rather than on
                    // release), so tap twice and hold opens command mode.
                    move || matches!(&*watch.phase.lock(), Phase::Recording { started, .. } if started.elapsed() >= keylogic::DOUBLE_TAP),
                );
            }

            if register_hotkey(&handle, &core, &stored.prefs.hotkey).is_err() && stored.prefs.hotkey != config::DEFAULT_HOTKEY {
                let _ = register_hotkey(&handle, &core, config::DEFAULT_HOTKEY);
            }

            pill::create(&handle)?;
            pill::SPOT.set_spot(stored.pill_spot);
            callcard::SPOT.set_spot(stored.callcard_spot);
            spawn_call_watcher(handle.clone(), core.clone());
            build_tray(&handle)?;

            if let Some(w) = handle.get_webview_window("main") {
                if let Ok(theme) = w.theme() {
                    let _ = w.set_background_color(Some(backdrop(theme)));
                }
            }

            if !hidden || !stored.onboarded || stored.setup_version < config::SETUP_VERSION {
                show_main(&handle);
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::ThemeChanged(theme) = event {
                if window.label() == "main" {
                    let _ = window.set_background_color(Some(backdrop(*theme)));
                }
            }
            if let WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "main" {
                    api.prevent_close();
                    let _ = window.hide();
                    // The settings' mic check lets go of the mic while the
                    // window is closed (the page starts it again on opening).
                    if let Some(core) = window.try_state::<Shared>() {
                        if let Some(rec) = core.mic_test.lock().take() {
                            std::thread::spawn(move || drop(rec.finish()));
                        }
                    }
                    let _ = window.emit_to("main", "main:shown", false);
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            pill::pill_hitbox,
            spot::spot_drag_start,
            spot::spot_reset,
            bootstrap,
            diagnostics::review_diagnostics,
            save_settings,
            set_onboarded,
            prepare_voice_detector,
            save_key,
            delete_key,
            test_key,
            toggle_dictation,
            pause_hotkey,
            window_key,
            present_apps,
            running_apps,
            app_icons,
            pick_window_start,
            pick_window_cancel,
            pick_window_click,
            list_mics,
            mic_test_start,
            mic_test_stop,
            copy_text,
            history_delete,
            history_update,
            history_clear,
            dictation_audio,
            dictation_retry,
            accessibility_granted,
            open_accessibility_settings,
            system_audio_permission,
            request_system_audio,
            local_models,
            apple_ai_status,
            llm_status,
            open_apple_intelligence_settings,
            apple_speech_status,
            apple_speech_prepare,
            sync_status,
            sync_now,
            account_status,
            account_sign_in,
            account_cancel_sign_in,
            account_sign_out,
            account_delete,
            account_sync_now,
            transcripts_list,
            transcript_delete,
            transcript_rename,
            transcript_delete_audio,
            transcript_them_name,
            transcript_markdown,
            call_audio_info,
            call_audio_chunk,
            transcribe_file,
            transcript_summarize,
            calls_ask,
            calendar_status,
            calendar_connect,
            calendar_disconnect,
            meeting_start,
            meeting_stop,
            meeting_active,
            meeting_live,
            meeting_hears_computer,
            callcard_record,
            callcard_dismiss,
            callcard_never,
            callcard_current,
            callcard_open,
            save_text,
            local_download,
            local_delete,
            ai_tools_status,
            ai_tools_set,
            learn_answer,
        ])
        .build(context)
        .expect("error while running CommaBird");

    // Configure the event loop before launch so a hidden icon stays hidden
    // during startup, including background launches at login.
    #[cfg(target_os = "macos")]
    let app = {
        let mut app = app;
        if let Ok(dir) = app.path().app_config_dir() {
            let hidden = config::load(&dir.join("settings.json")).prefs.hide_dock_icon;
            app.set_activation_policy(dock::policy(hidden));
        }
        app
    };

    app.run(|_app, event| {
        #[cfg(target_os = "macos")]
        if let tauri::RunEvent::Reopen { .. } = event {
            reopen_main(_app);
        }
        if let tauri::RunEvent::Exit = event {
            flush_history();
            if let Some(core) = _app.try_state::<Shared>() {
                if let Some(s) = core.silenced.lock().take() {
                    outmute::restore(&s, &core.mute_marker);
                }
            }
            #[cfg(target_os = "macos")]
            exit_now(0);
        }
    });
}

#[tauri::command]
fn apple_ai_status() -> apple_ai::Status {
    apple_ai::status()
}

#[tauri::command]
fn llm_status() -> llm::Status {
    llm::status()
}

#[tauri::command]
fn local_models() -> Vec<local::ModelInfo> {
    local::list()
}

#[tauri::command]
async fn local_download(app: AppHandle, id: String) -> Result<(), String> {
    local::download(app, id).await
}

#[tauri::command]
async fn local_delete(id: String) -> Result<(), String> {
    // Offline cleanup may hold the file open.
    if let Some(file) = local::file_of(&id).filter(|_| local::is_text_model(&id)) {
        llm::release(&file).await;
    }
    local::delete(&id)
}

// ---- sync ----------------------------------------------------------------

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct SyncApplied {
    settings: serde_json::Value,
    prefs: Prefs,
}

/// One sync pass; tells the window when words or snippets came in.
fn run_sync(app: &AppHandle, core: &Shared) {
    // Signed in, the account takes over from the folder.
    if account::current().is_some() {
        return;
    }
    let mut s = core.stored.lock();
    if s.prefs.sync_folder.is_empty() {
        return;
    }
    let before = s.clone();
    match sync::sync(&mut s) {
        Ok(changed) => {
            *core.sync_error.lock() = None;
            if changed {
                let _ = config::save(&core.settings_path, &s);
                let pulled = !serde_json::to_value(&before.settings).ok().eq(&serde_json::to_value(&s.settings).ok())
                    || serde_json::to_value(&before.prefs.snippets).ok() != serde_json::to_value(&s.prefs.snippets).ok()
                    || serde_json::to_value(&before.prefs.app_styles).ok() != serde_json::to_value(&s.prefs.app_styles).ok()
                    || before.prefs.ignored_apps != s.prefs.ignored_apps;
                if pulled {
                    let _ = app.emit("sync:applied", SyncApplied { settings: s.settings.clone(), prefs: s.prefs.clone() });
                }
            }
        }
        Err(e) => *core.sync_error.lock() = Some(e),
    }
}

fn spawn_sync_loop(app: AppHandle, core: Shared) {
    std::thread::spawn(move || loop {
        run_sync(&app, &core);
        std::thread::sleep(Duration::from_secs(20));
    });
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SyncStatus {
    error: Option<String>,
    suggestions: Vec<(String, String)>,
}

#[tauri::command]
fn sync_status(core: State<'_, Shared>) -> SyncStatus {
    SyncStatus { error: core.sync_error.lock().clone(), suggestions: sync::suggestions() }
}

#[tauri::command]
fn sync_now(app: AppHandle, core: State<'_, Shared>) -> Option<String> {
    run_sync(&app, core.inner());
    core.sync_error.lock().clone()
}

// ---- account ---------------------------------------------------------------

/// This computer's API keys, in full, for the account to carry.
fn local_keys() -> std::collections::BTreeMap<String, String> {
    PROVIDER_IDS.iter().filter_map(|id| keys::get(id).map(|k| (id.to_string(), k))).collect()
}

/// One sync with the account: read it, merge, apply here, write it back if
/// it changed (again from the top when another computer wrote in between).
async fn account_sync(app: &AppHandle, core: &Shared) -> Result<(), String> {
    let _one_at_a_time = account::sync_guard().await;
    let Some(acct) = account::current() else { return Ok(()) };
    for _ in 0..4 {
        let (remote, version) = account::fetch(&acct.uid).await?;
        // Keychain reads can be slow, so they happen before taking the lock.
        let wants_keys = core.stored.lock().prefs.sync_keys || remote.as_ref().is_some_and(|f| f.keys.items.on);
        let mine = if wants_keys { tauri::async_runtime::spawn_blocking(local_keys).await.unwrap_or_default() } else { Default::default() };

        let scope = sync::Scope { account: true, joining: !acct.joined };
        let (out, applied) = {
            let mut s = core.stored.lock();
            let before = s.prefs.sync_stamps.clone();
            let out = sync::merge(&mut s, remote, scope, sync::now_ms(), || mine);
            if out.changed_local || s.prefs.sync_stamps != before {
                let _ = config::save(&core.settings_path, &s);
            }
            let applied = out.changed_local.then(|| SyncApplied { settings: s.settings.clone(), prefs: s.prefs.clone() });
            (out, applied)
        };

        if let Some(payload) = applied {
            let _ = app.emit("sync:applied", payload);
        }
        let mut keys_came_in = false;
        for (provider, key) in &out.keys_in {
            if PROVIDER_IDS.contains(&provider.as_str()) && keys::set(provider, key).is_ok() {
                keys_came_in = true;
            }
        }
        if keys_came_in {
            let _ = app.emit("keys:changed", key_map());
        }

        if !out.changed_file || account::store(&acct.uid, &out.file, version.as_deref()).await? {
            account::synced(sync::now_ms());
            let _ = app.emit("account:changed", account::status());
            return Ok(());
        }
        // Another computer wrote first: read theirs and go again.
    }
    Err("Your other computers are busy syncing. CommaBird will try again shortly.".into())
}

async fn account_sync_reporting(app: &AppHandle, core: &Shared) {
    if let Err(e) = account_sync(app, core).await {
        diag::log(&format!("account sync: {e}"));
        account::set_error(Some(e));
        let _ = app.emit("account:changed", account::status());
    }
}

fn spawn_account_sync(app: &AppHandle, core: &Shared) {
    let (app, core) = (app.clone(), core.clone());
    tauri::async_runtime::spawn(async move { account_sync_reporting(&app, &core).await });
}

/// Every two minutes while signed in, starting shortly after launch.
fn spawn_account_loop(app: AppHandle, core: Shared) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(3)).await;
        loop {
            if account::current().is_some() {
                account_sync_reporting(&app, &core).await;
            }
            tokio::time::sleep(Duration::from_secs(120)).await;
        }
    });
}

#[tauri::command]
fn account_status() -> account::Status {
    account::status()
}

#[tauri::command]
async fn account_sign_in(app: AppHandle, core: State<'_, Shared>) -> Result<account::Status, String> {
    use tauri_plugin_opener::OpenerExt;
    let opener = app.clone();
    let _ = app.emit("account:changed", account::Status { signing_in: true, ..account::status() });
    let result = account::sign_in(move |url| opener.opener().open_url(url, None::<&str>).map_err(|e| format!("Couldn't open your browser: {e}"))).await;
    if let Err(e) = result {
        let _ = app.emit("account:changed", account::status());
        return Err(e);
    }
    show_main(&app);
    diag::log("signed in to the account");
    account_sync_reporting(&app, core.inner()).await;
    let status = account::status();
    let _ = app.emit("account:changed", status.clone());
    Ok(status)
}

#[tauri::command]
fn account_cancel_sign_in() {
    account::cancel_sign_in();
}

#[tauri::command]
async fn account_sign_out(app: AppHandle, core: State<'_, Shared>) -> Result<account::Status, String> {
    // Let a sync in progress finish first, so it can't write after this.
    let _wait = account::sync_guard().await;
    account::sign_out();
    // The key switch belongs to the account; it starts off for the next one.
    {
        let mut s = core.stored.lock();
        if s.prefs.sync_keys {
            s.prefs.sync_keys = false;
            let _ = config::save(&core.settings_path, &s);
            let _ = app.emit("sync:applied", SyncApplied { settings: s.settings.clone(), prefs: s.prefs.clone() });
        }
    }
    diag::log("signed out of the account");
    Ok(account::status())
}

#[tauri::command]
async fn account_delete(app: AppHandle, core: State<'_, Shared>) -> Result<account::Status, String> {
    let _wait = account::sync_guard().await;
    account::delete_account().await?;
    {
        let mut s = core.stored.lock();
        if s.prefs.sync_keys {
            s.prefs.sync_keys = false;
            let _ = config::save(&core.settings_path, &s);
            let _ = app.emit("sync:applied", SyncApplied { settings: s.settings.clone(), prefs: s.prefs.clone() });
        }
    }
    diag::log("deleted the account");
    Ok(account::status())
}

#[tauri::command]
async fn account_sync_now(app: AppHandle, core: State<'_, Shared>) -> Result<account::Status, String> {
    account_sync_reporting(&app, core.inner()).await;
    Ok(account::status())
}

// ---- transcripts -------------------------------------------------------------

#[tauri::command]
fn transcripts_list(core: State<'_, Shared>) -> Vec<files::Transcript> {
    core.transcripts.list()
}

/// Deletes a call's audio folder, only ever one inside the calls folder.
fn remove_call_audio(core: &Shared, t: &files::Transcript) {
    if let Some(dir) = &t.audio {
        let dir = PathBuf::from(dir);
        if dir.starts_with(&core.calls_dir) && dir != core.calls_dir {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

#[tauri::command]
fn transcript_delete(core: State<'_, Shared>, id: String) {
    if let Some(t) = core.transcripts.get(&id) {
        remove_call_audio(core.inner(), &t);
    }
    core.transcripts.delete(&id);
}

/// Keeps a call's transcript but deletes its recording.
#[tauri::command]
fn transcript_delete_audio(core: State<'_, Shared>, id: String) -> Option<files::Transcript> {
    let t = core.transcripts.get(&id)?;
    remove_call_audio(core.inner(), &t);
    core.transcripts.update(&id, |t| t.audio = None)
}

/// A call's recording as the player needs it: how long it runs, and the
/// gain that brings each side's talking to a comfortable level.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CallAudio {
    duration_ms: u64,
    /// [you, them]
    gains: [f32; 2],
}

/// The folder of a saved call's recording, only ever one inside the calls folder.
fn call_audio_dir(core: &Shared, id: &str) -> Option<PathBuf> {
    let dir = PathBuf::from(core.transcripts.get(id)?.audio?);
    (dir.starts_with(&core.calls_dir) && dir != core.calls_dir && dir.join("me.wav").is_file()).then_some(dir)
}

/// What the player needs before it plays a call (`None` once its recording
/// is gone).
#[tauri::command]
async fn call_audio_info(core: State<'_, Shared>, id: String) -> Result<Option<CallAudio>, String> {
    let Some(dir) = call_audio_dir(core.inner(), &id) else {
        return Ok(None);
    };
    tauri::async_runtime::spawn_blocking(move || {
        let (me, them) = (dir.join("me.wav"), dir.join("them.wav"));
        let len = callaudio::wav_samples(&me).map_err(|e| e.to_string())?.max(callaudio::wav_samples(&them).unwrap_or(0));
        let gain = |p: &std::path::Path| callaudio::speech_level(p).map(callaudio::listening_gain).unwrap_or(1.0);
        Ok(Some(CallAudio { duration_ms: len * 1000 / dsp::TARGET_RATE as u64, gains: [gain(&me), gain(&them)] }))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// A stretch of a saved call, both sides mixed, as 16 kHz 16-bit mono
/// samples (little-endian): the player asks for the call a few seconds at a
/// time, so even an hour-long recording never sits in memory.
#[tauri::command]
async fn call_audio_chunk(core: State<'_, Shared>, id: String, from_ms: u64, ms: u64, gains: [f32; 2]) -> Result<tauri::ipc::Response, String> {
    let dir = call_audio_dir(core.inner(), &id).ok_or("This call's recording was deleted.")?;
    let rate = dsp::TARGET_RATE as u64;
    let (from, n) = (from_ms * rate / 1000, (ms.min(60_000) * rate / 1000) as usize);
    let bytes = tauri::async_runtime::spawn_blocking(move || -> Result<Vec<u8>, String> {
        let me = callaudio::read_wav_range(&dir.join("me.wav"), from, n).map_err(|e| e.to_string())?;
        let them_path = dir.join("them.wav");
        let them = if them_path.is_file() { callaudio::read_wav_range(&them_path, from, n).map_err(|e| e.to_string())? } else { Vec::new() };
        let g = |v: f32| if v.is_finite() { v.clamp(0.0, 8.0) } else { 1.0 };
        Ok(callaudio::mix_for_listening(&me, &them, (g(gains[0]), g(gains[1]))))
    })
    .await
    .map_err(|e| e.to_string())??;
    Ok(tauri::ipc::Response::new(bytes))
}

/// Names the other side of a call ("Nick" instead of "Them").
#[tauri::command]
fn transcript_them_name(core: State<'_, Shared>, id: String, name: String) -> Option<files::Transcript> {
    let name = name.trim().to_string();
    core.transcripts.update(&id, |t| {
        t.them_name = (!name.is_empty()).then(|| name.clone());
        if !t.lines.is_empty() {
            t.text = calllines::text(&t.lines, &name);
        }
    })
}

/// A transcript as Markdown, for saving: the summary when there is one,
/// then who said what and when.
#[tauri::command]
fn transcript_markdown(core: State<'_, Shared>, id: String) -> Result<String, String> {
    let t = core.transcripts.get(&id).ok_or("That transcript is gone.")?;
    if !t.lines.is_empty() {
        return Ok(calllines::markdown(&t.title, &t.lines, t.them_name.as_deref().unwrap_or(""), t.summary.as_deref()));
    }
    let mut out = format!("# {}\n\n", t.title.trim());
    if let Some(s) = t.summary.as_deref().filter(|s| !s.trim().is_empty()) {
        out.push_str(&format!("## Summary\n\n{}\n\n## Transcript\n\n", s.trim()));
    }
    out.push_str(t.text.trim());
    out.push('\n');
    Ok(out)
}

#[tauri::command]
fn transcript_rename(core: State<'_, Shared>, id: String, title: String) -> Option<files::Transcript> {
    core.transcripts.update(&id, |t| t.title = title)
}

#[tauri::command]
async fn transcribe_file(app: AppHandle, core: State<'_, Shared>, path: String) -> Result<files::Transcript, String> {
    let core = core.inner().clone();
    let cfg = on_device_config(&core)?;
    files::transcribe_file(app, core.transcripts.clone(), path, cfg).await
}

#[tauri::command]
async fn transcript_summarize(core: State<'_, Shared>, id: String) -> Result<files::Transcript, String> {
    let core = core.inner().clone();
    let t = core.transcripts.get(&id).ok_or("That transcript is gone.")?;
    let cfg = on_device_ai(&core);
    if cfg.cleanup.api == "none" {
        return Err(on_device_ai_missing());
    }
    let summary = pipeline::summarize(&t.text, &cfg).await.map_err(|e| e.message)?;
    core.transcripts.update(&id, |t| t.summary = Some(summary)).ok_or_else(|| "That transcript is gone.".into())
}

// ---- Google Calendar ------------------------------------------------------------

/// The Google account whose calendar names calls, if one is connected.
#[tauri::command]
fn calendar_status() -> Option<String> {
    calendar::connected()
}

#[tauri::command]
async fn calendar_connect(app: AppHandle) -> Result<String, String> {
    use tauri_plugin_opener::OpenerExt;
    let opener = app.clone();
    let email = calendar::connect(move |url| opener.opener().open_url(url, None::<&str>).map_err(|e| format!("Couldn't open your browser: {e}"))).await?;
    show_main(&app);
    Ok(email)
}

#[tauri::command]
async fn calendar_disconnect() {
    calendar::disconnect().await;
}

/// An answer to a question about past calls and files, and the excerpts it
/// cites (see callask.rs).
#[derive(Serialize)]
struct CallsAnswer {
    text: String,
    sources: Vec<callask::Source>,
}

/// Answers a question from the calls and files transcribed so far.
/// `offset_min` is the local time zone's minutes ahead of UTC, for the
/// days the excerpts are dated with.
#[tauri::command]
async fn calls_ask(core: State<'_, Shared>, question: String, offset_min: i32) -> Result<CallsAnswer, String> {
    let core = core.inner().clone();
    let question = question.trim().to_string();
    if question.is_empty() {
        return Err("Type a question first.".into());
    }
    let cfg = on_device_ai(&core);
    if cfg.cleanup.api == "none" {
        return Err(on_device_ai_missing());
    }
    // Apple's on-device model has a 4,096-token window; the offline model
    // runs with 8,192.
    let budget = match cfg.cleanup.api.as_str() {
        "apple" => 5_000,
        "local" => 9_000,
        _ => 14_000,
    };
    let items = core.transcripts.list();
    let people: Vec<String> = items.iter().map(|t| t.event.as_ref().map(|e| e.people.join(", ")).unwrap_or_default()).collect();
    // What was dictated counts too: the words as they were typed.
    let said: Vec<Entry> = core.history.lock().iter().filter(|e| e.error.is_none() && !e.text.trim().is_empty()).cloned().collect();
    let said_titles: Vec<String> = said.iter().map(|e| e.app.as_deref().map_or("Dictated".to_string(), |a| format!("Dictated into {a}"))).collect();
    let picked = {
        let mut docs: Vec<callask::Doc> = items
            .iter()
            .zip(&people)
            .map(|(t, people)| callask::Doc {
                id: &t.id,
                title: &t.title,
                created_ms: t.created_at,
                summary: t.summary.as_deref(),
                lines: &t.lines,
                text: &t.text,
                them: t.them_name.as_deref().unwrap_or(""),
                people,
                dictation: false,
            })
            .collect();
        docs.extend(said.iter().zip(&said_titles).map(|(e, title)| callask::Doc {
            id: &e.id,
            title,
            created_ms: e.created_at as i64,
            summary: None,
            lines: &[],
            text: &e.text,
            them: "",
            people: "",
            dictation: true,
        }));
        callask::prompt(&question, &docs, sync::now_ms(), offset_min, budget)
    };
    let Some((user, sources)) = picked else {
        return Err("There's nothing to ask about yet. Dictate something, record a call or transcribe a file first.".into());
    };
    let started = std::time::Instant::now();
    let answer = pipeline::ask(callask::SYSTEM, &user, &cfg).await.map_err(|e| e.message)?;
    let (text, cited) = callask::tidy(&answer, sources.len());
    let mut sources = sources;
    callask::point(&mut sources, &text);
    diag::log(&format!(
        "ask: {} excerpts ({} chars) from {} transcripts and {} dictations, {} cited, {} ms",
        sources.len(),
        user.len(),
        items.len(),
        said.len(),
        cited.len(),
        started.elapsed().as_millis()
    ));
    let sources = sources.into_iter().filter(|s| cited.contains(&s.n)).collect();
    Ok(CallsAnswer { text, sources })
}

#[tauri::command]
fn meeting_start(app: AppHandle, core: State<'_, Shared>) -> Result<meeting::Started, String> {
    start_meeting(&app, core.inner())
}

#[tauri::command]
async fn meeting_stop(app: AppHandle, core: State<'_, Shared>) -> Result<files::Transcript, String> {
    stop_meeting(app, core.inner().clone()).await
}

/// Transcribe (calls, files, their notes and titles, Ask) runs only on
/// this computer, independently of the provider chosen for dictation.
///
/// The settings it runs with: speech by the offline model for the language
/// (Parakeet, else a downloaded Whisper model, else Apple speech on a Mac),
/// notes and answers by the offline AI model (Windows, Linux) or Apple
/// Intelligence (Mac). With no AI model here `cleanup.api` is "none", which
/// pipeline::chat refuses, so nothing can reach a provider. An error when
/// no speech model is here.
fn on_device_config(core: &Shared) -> Result<NativeConfig, String> {
    let mut cfg = on_device_ai(core);
    cfg.stt = on_device_speech(&cfg.language).ok_or(SPEECH_MISSING)?;
    Ok(cfg)
}

const SPEECH_MISSING: &str =
    "Transcribe runs on this computer. Download the speech model under Settings > General > Transcribe first.";

/// The offline speech model for `language`, or Apple speech on a Mac.
fn on_device_speech(language: &str) -> Option<config::Endpoint> {
    let endpoint = |provider: &str, model: &str| config::Endpoint {
        provider: provider.into(),
        api: provider.into(),
        base_url: String::new(),
        model: model.into(),
    };
    if let Some(id) = local::transcribe_model(language) {
        return Some(endpoint("local", id));
    }
    if cfg!(target_os = "macos") && apple_speech_problem(language).is_none() {
        return Some(endpoint("apple", "on-device"));
    }
    None
}

/// The user's settings with notes and answers on this computer: see
/// on_device_config. Speech is left as it is (callers that transcribe set it).
fn on_device_ai(core: &Shared) -> NativeConfig {
    let mut cfg = core.stored.lock().config.clone();
    let (provider, model) = if cfg!(target_os = "macos") {
        if apple_ai::problem().is_none() {
            ("apple", "on-device".to_string())
        } else {
            ("none", String::new())
        }
    } else {
        match local::notes_model(&cfg.cleanup.model).filter(|_| llm::supported()) {
            Some(id) => ("local", id.to_string()),
            None => ("none", String::new()),
        }
    };
    cfg.cleanup = config::Cleanup {
        enabled: provider != "none",
        provider: provider.into(),
        api: provider.into(),
        base_url: String::new(),
        model,
    };
    cfg
}

/// Why notes and Ask can't run here, when they can't.
fn on_device_ai_missing() -> String {
    if cfg!(target_os = "macos") {
        let why = apple_ai::problem().unwrap_or("Apple Intelligence isn't available right now.");
        format!("Call notes and Ask run on this computer with Apple Intelligence. {why}")
    } else {
        "Call notes and Ask run on this computer. Download the AI model under Settings > General > Transcribe first.".into()
    }
}

/// Starts recording a call, from the Transcribe page or the call card.
/// Every screen hears of it (meeting:started).
fn start_meeting(app: &AppHandle, core: &Shared) -> Result<meeting::Started, String> {
    let cfg = on_device_config(core)?;
    let mut m = core.meeting.lock();
    if m.is_some() {
        return Err("A recording is already running.".into());
    }
    let mic = core.stored.lock().prefs.mic.clone();
    let (rec, info) = meeting::start(app.clone(), &mic, &core.calls_dir, cfg)?;
    let words = rec.words.clone();
    *m = Some(rec);
    drop(m);
    // Who was invited, so their names come out spelled right.
    if calendar::connected().is_some() {
        tauri::async_runtime::spawn(async move {
            let now = sync::now_ms();
            if let Ok(Ok(Some(ev))) = tokio::time::timeout(Duration::from_secs(8), calendar::event_for(now, now + 60_000)).await {
                let names = calevent::spoken_names(&ev.people);
                diag::log(&format!("calendar: {} invited names join this call's words", names.len()));
                *words.lock() = names;
            }
        });
    }
    let _ = app.emit("meeting:started", info.clone());
    update_tray_tip(app);
    Ok(info)
}

/// Stops the call being recorded and finishes its transcript, whoever
/// stopped it (the page, or the call ending). Every screen hears how it
/// went: meeting:stopping, then meeting:finished with the transcript or
/// meeting:failed with why.
async fn stop_meeting(app: AppHandle, core: Shared) -> Result<files::Transcript, String> {
    let meeting = core.meeting.lock().take().ok_or("No meeting is being recorded.")?;
    let call_app = core.call_app.lock().take();
    let _ = app.emit("meeting:stopping", ());
    update_tray_tip(&app);
    let t = match meeting::finish(app.clone(), core.transcripts.clone(), meeting).await {
        Ok(t) => t,
        Err(e) => {
            let _ = app.emit("meeting:failed", e.clone());
            return Err(e);
        }
    };
    // "Discord call, 23 min" says more than "Call, 23 min".
    let t = match call_app.as_deref().zip(t.title.strip_prefix("Call, ")) {
        Some((a, rest)) => {
            let title = format!("{a} call, {rest}");
            core.transcripts.update(&t.id, |x| x.title = title).unwrap_or(t)
        }
        None => t,
    };
    let t = name_from_calendar(&core, t).await;
    let _ = app.emit("meeting:finished", t.clone());
    write_call_notes(&app, &core, &t);
    Ok(t)
}

/// Names a saved call after the calendar meeting it was part of, when a
/// Google Calendar is connected: its title, who else was invited, and the
/// other side's name when one other person was.
async fn name_from_calendar(core: &Shared, t: files::Transcript) -> files::Transcript {
    if calendar::connected().is_none() {
        return t;
    }
    let (start, end) = (t.created_at - t.duration_ms as i64, t.created_at);
    let found = match tokio::time::timeout(Duration::from_secs(6), calendar::event_for(start, end)).await {
        Ok(Ok(e)) => e,
        Ok(Err(e)) => {
            diag::log(&format!("calendar: {e}"));
            None
        }
        Err(_) => {
            diag::log("calendar: no answer in 6 s");
            None
        }
    };
    let Some(ev) = found else { return t };
    diag::log(&format!("calendar: the call was a meeting with {} others", ev.people.len()));
    let them = (ev.people.len() == 1).then(|| calevent::first_name(&ev.people[0])).filter(|n| !n.is_empty());
    core.transcripts
        .update(&t.id, |x| {
            if !ev.title.is_empty() {
                x.title = ev.title.clone();
            }
            if x.them_name.is_none() && calllines::two_sided(&x.lines) {
                if let Some(n) = &them {
                    x.them_name = Some(n.clone());
                    x.text = calllines::text(&x.lines, n);
                }
            }
            x.event = Some(ev.clone());
        })
        .unwrap_or(t)
}

/// Writes notes on a saved call (key points, decisions, action items) and
/// names the call after what it was about, when the person wants notes.
/// The screen hears of it as transcript:changed.
fn write_call_notes(app: &AppHandle, core: &Shared, t: &files::Transcript) {
    let on = core.stored.lock().prefs.call_notes;
    // A few words aren't worth notes.
    if !on || t.text.split_whitespace().count() < 25 {
        return;
    }
    let cfg = on_device_ai(core);
    if cfg.cleanup.api == "none" {
        diag::log("call notes: no AI model on this computer");
        let _ = app.emit("meeting:notes-failed", (t.id.clone(), on_device_ai_missing()));
        return;
    }
    // A meeting's calendar title stays; the AI names the rest.
    let keep_title = t.event.as_ref().is_some_and(|e| !e.title.is_empty());
    let text = match &t.event {
        Some(e) if !e.people.is_empty() => format!("Meeting: {}\nInvited: {}\n\n{}", t.title, e.people.join(", "), t.text),
        _ => t.text.clone(),
    };
    let (app, core, id, first_title) = (app.clone(), core.clone(), t.id.clone(), t.title.clone());
    let _ = app.emit("meeting:notes", id.clone());
    tauri::async_runtime::spawn(async move {
        let notes = match pipeline::summarize(&text, &cfg).await {
            Ok(n) => n,
            Err(e) => {
                diag::log(&format!("call notes: {}", e.message));
                let _ = app.emit("meeting:notes-failed", (id, e.message));
                return;
            }
        };
        let title = if keep_title { None } else { pipeline::title_for(&notes, &cfg).await.ok().flatten() };
        let changed = core.transcripts.update(&id, |x| {
            x.summary = Some(notes);
            // Unless the person renamed it meanwhile.
            if let Some(n) = title.filter(|_| x.title == first_title) {
                x.title = n;
            }
        });
        if let Some(t) = changed {
            callcard::retitle(&app, &t.id, &t.title);
            let _ = app.emit("transcript:changed", t);
        }
    });
}

/// Watches which apps use the mic. When a call app starts (Discord, Zoom,
/// Teams, a browser for Meet), the call card offers to record; a recording
/// follows the call app it started with and stops once that app has let go
/// of the mic for a few seconds (the call ended).
fn spawn_call_watcher(app: AppHandle, core: Shared) {
    const EVERY: Duration = Duration::from_secs(2);
    const ENDED_AFTER: Duration = Duration::from_secs(8);
    // A recording started by hand follows a call app that starts within
    // this long; one that shows up later (a site's mic check during a
    // meeting in a room) isn't taken for the call.
    const ADOPT_WITHIN: Duration = Duration::from_secs(120);
    std::thread::spawn(move || {
        // Apps already offered (or recorded) while they keep the mic.
        let mut offered: Vec<&'static str> = Vec::new();
        let mut recording_since: Option<Instant> = None;
        let mut gone_since: Option<Instant> = None;
        let mut said = false;
        loop {
            std::thread::sleep(EVERY);
            let Some(users) = calldetect::mic_users() else {
                if !said {
                    diag::log("call watch: this system doesn't say which apps use the mic");
                    said = true;
                }
                std::thread::sleep(Duration::from_secs(60));
                continue;
            };
            let mut calls: Vec<&'static str> = Vec::new();
            for a in users.iter().filter_map(|u| u.call_app()) {
                if !calls.contains(&a) {
                    calls.push(a);
                }
            }
            offered.retain(|a| calls.contains(a));
            let (offer_on, never, stop_on) = {
                let s = core.stored.lock();
                (s.prefs.offer_calls, s.prefs.never_offer_apps.clone(), s.prefs.stop_after_call)
            };
            if core.meeting.lock().is_none() {
                recording_since = None;
                gone_since = None;
                *core.call_app.lock() = None;
                if let Some(&a) = calls.iter().find(|a| !offered.contains(a)) {
                    offered.push(a);
                    let asked_never = never_offers(&never, a);
                    diag::log(&format!("call watch: {a} started using the mic{}", if asked_never { " (never offered for it)" } else { "" }));
                    if offer_on && !asked_never {
                        callcard::show(&app, callcard::Card::Offer { app: a.to_string() }, 25);
                    }
                }
                continue;
            }
            // Recording: no offers for the apps in this call afterwards.
            for a in &calls {
                if !offered.contains(a) {
                    offered.push(a);
                }
            }
            let since = *recording_since.get_or_insert_with(Instant::now);
            let followed = {
                let mut f = core.call_app.lock();
                if f.is_none() && since.elapsed() < ADOPT_WITHIN {
                    *f = calls.first().map(|a| a.to_string());
                }
                f.clone()
            };
            let Some(a) = followed else { continue };
            if calls.iter().any(|c| *c == a) {
                gone_since = None;
                continue;
            }
            let gone = *gone_since.get_or_insert_with(Instant::now);
            if stop_on && gone.elapsed() >= ENDED_AFTER {
                gone_since = None;
                recording_since = None;
                diag::log(&format!("call watch: {a} let go of the mic; the call ended, stopping the recording"));
                let (app, core) = (app.clone(), core.clone());
                tauri::async_runtime::spawn(async move {
                    // Nobody pressed stop, so the card says how it went.
                    let card = match stop_meeting(app.clone(), core).await {
                        Ok(t) => callcard::Card::Saved { id: t.id, title: t.title, lines: t.lines.len() },
                        Err(e) => callcard::Card::Problem { title: "The call ended".into(), message: e },
                    };
                    callcard::show(&app, card, 15);
                });
            }
        }
    });
}

/// The call card's Record button.
#[tauri::command]
fn callcard_record(app: AppHandle, core: State<'_, Shared>, call_app: String) -> Result<(), String> {
    let core = core.inner().clone();
    match start_meeting(&app, &core) {
        Ok(_) => {
            *core.call_app.lock() = Some(call_app.clone());
            let auto_stop = core.stored.lock().prefs.stop_after_call;
            callcard::show(&app, callcard::Card::Recording { app: call_app, auto_stop }, 6);
            Ok(())
        }
        Err(e) => {
            let card = callcard::Card::Problem { title: "Couldn’t record the call".into(), message: e.clone() };
            callcard::show(&app, card, 12);
            Err(e)
        }
    }
}

/// What the call card shows, for its page once it has loaded.
#[tauri::command]
fn callcard_current() -> callcard::Card {
    callcard::current()
}

#[tauri::command]
fn callcard_dismiss(app: AppHandle) {
    callcard::hide(&app);
}

/// Whether the user told the card never to ask about this call app.
fn never_offers(never: &[String], call_app: &str) -> bool {
    never.iter().any(|n| n.eq_ignore_ascii_case(call_app))
}

/// The call card's Never button: no more offers for this app (Settings > Calls
/// lists it, to turn it back on).
#[tauri::command]
fn callcard_never(app: AppHandle, core: State<'_, Shared>, call_app: String) {
    callcard::hide(&app);
    let mut s = core.stored.lock();
    if !never_offers(&s.prefs.never_offer_apps, &call_app) {
        s.prefs.never_offer_apps.push(call_app.clone());
        let _ = config::save(&core.settings_path, &s);
        // The window listens for this to pick up settings changed elsewhere.
        let _ = app.emit("sync:applied", SyncApplied { settings: s.settings.clone(), prefs: s.prefs.clone() });
    }
    drop(s);
    diag::log(&format!("call card: never offer for {call_app}"));
}

/// Opens the Transcribe page from the call card, on a call when it names one.
#[tauri::command]
fn callcard_open(app: AppHandle, id: Option<String>) {
    callcard::hide(&app);
    show_main(&app);
    let _ = app.emit_to("main", "nav", Nav { page: "transcribe", open: id });
}

#[derive(Clone, Serialize)]
struct Nav {
    page: &'static str,
    open: Option<String>,
}

/// The lines so far of the call being recorded (for a page opened mid-call).
#[tauri::command]
fn meeting_live(core: State<'_, Shared>) -> Option<meeting::LiveLines> {
    core.meeting.lock().as_ref().map(meeting::live)
}

/// Writes a transcript to a path the person picked in the save dialog.
#[tauri::command]
fn save_text(path: String, text: String) -> Result<(), String> {
    std::fs::write(&path, text).map_err(|e| format!("Couldn't save the file: {e}"))
}

#[tauri::command]
fn meeting_active(core: State<'_, Shared>) -> bool {
    core.meeting.lock().is_some()
}

/// Whether a recorded call hears the computer's sound (the other side) here.
#[tauri::command]
fn meeting_hears_computer() -> bool {
    sysaudio::supported()
}

/// The tray's "Game chat in games" check, kept so settings can update it.
struct GameChatItem(CheckMenuItem<tauri::Wry>);

/// Applies the game mode setting and keeps the tray check in step.
/// The tray's tooltip says when CommaBird is stepping aside, and why.
fn update_tray_tip(app: &AppHandle) {
    let Some(tray) = app.tray_by_id("commabird") else { return };
    let recording = app.try_state::<Shared>().is_some_and(|c| c.meeting.lock().is_some());
    let tip = if recording {
        "CommaBird Source: recording a call".into()
    } else if let Some(name) = ignore::active_name() {
        format!("CommaBird Source: off in {name}")
    } else if games::chat() {
        "CommaBird Source: game chat".into()
    } else if games::paused() {
        "CommaBird Source: paused for your game".into()
    } else {
        "CommaBird Source".into()
    };
    let _ = tray.set_tooltip(Some(tip));
}

fn apply_game_mode(app: &AppHandle, mode: &str) {
    games::set_mode(mode);
    if let Some(item) = app.try_state::<GameChatItem>() {
        let _ = item.0.set_checked(mode == "chat");
    }
}

/// Tray switch: game chat on, or back to pausing in games.
fn toggle_game_chat(app: &AppHandle, core: &Shared) {
    let mut s = core.stored.lock();
    s.prefs.game_mode = if s.prefs.game_mode == "chat" { "pause".into() } else { "chat".into() };
    let mode = s.prefs.game_mode.clone();
    let _ = config::save(&core.settings_path, &s);
    let payload = SyncApplied { settings: s.settings.clone(), prefs: s.prefs.clone() };
    drop(s);
    apply_game_mode(app, &mode);
    // The window listens for this to pick up settings changed elsewhere.
    let _ = app.emit("sync:applied", payload);
}

/// The colour behind the page, seen before it draws and, on a Mac, under the
/// see-through title bar: the page's own background for light or dark mode.
fn backdrop(theme: tauri::Theme) -> tauri::window::Color {
    match theme {
        tauri::Theme::Dark => tauri::window::Color(0x0e, 0x0c, 0x12, 0xff),
        _ => tauri::window::Color(0xfa, 0xf8, 0xf5, 0xff),
    }
}

fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Open CommaBird Source", true, None::<&str>)?;
    let dictate = MenuItem::with_id(app, "dictate", "Start dictation", true, None::<&str>)?;
    let copy_last = MenuItem::with_id(app, "copy-last", "Copy last dictation", true, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, "quit", "Quit CommaBird Source", true, None::<&str>)?;
    let chat_on = app.state::<Shared>().stored.lock().prefs.game_mode == "chat";
    let game_chat = CheckMenuItem::with_id(app, "game-chat", "Game chat in games", true, chat_on, None::<&str>)?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(app, &[&open, &dictate, &copy_last, &sep2, &game_chat, &sep, &quit])?;
    app.manage(GameChatItem(game_chat));

    let mut builder = TrayIconBuilder::with_id("commabird")
        .tooltip("CommaBird Source")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| {
            let core = app.state::<Shared>().inner().clone();
            match event.id().as_ref() {
                "open" => show_main(app),
                "dictate" => toggle(app, &core),
                "copy-last" => {
                    if let Some(e) = core.history.lock().iter().find(|e| !e.text.is_empty()) {
                        let _ = paste::copy(&e.text);
                    }
                }
                "game-chat" => toggle_game_chat(app, &core),
                "quit" => app.exit(0),
                _ => {}
            }
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                show_main(tray.app_handle());
            }
        });
    // A plain glyph, not the app's square icon, so it matches the other
    // tray icons: macOS colours a template image itself; on Windows the
    // colour follows the taskbar's light or dark mode.
    #[cfg(target_os = "macos")]
    {
        builder = builder.icon_templated(trayglyph::for_menu_bar());
    }
    #[cfg(windows)]
    {
        builder = builder.icon(trayglyph::for_taskbar(trayglyph::taskbar_is_light()));
    }
    #[cfg(target_os = "linux")]
    {
        builder = builder.icon(trayglyph::for_panel());
    }
    #[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
    {
        builder = builder.icon(trayglyph::glyph(32, [0xff, 0xff, 0xff]));
    }
    builder.build(app)?;
    #[cfg(windows)]
    trayglyph::spawn_theme_watcher(app.clone());
    Ok(())
}

/// WebKitGTK draws a blank window with NVIDIA's own driver unless its
/// DMA-BUF renderer is off. Runs before any thread starts.
#[cfg(target_os = "linux")]
fn linux_display_fixes() {
    if std::path::Path::new("/proc/driver/nvidia/version").exists() && std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    }
}

/// Whether CommaBird may hear the computer's sound, to take it out of the mic
/// while dictating (sysaudio::permission). Never asks.
#[tauri::command]
fn system_audio_permission() -> &'static str {
    sysaudio::permission()
}

/// macOS: asks for System Audio Recording, or, once refused, opens the
/// list in System Settings where it can be turned on.
#[tauri::command]
fn request_system_audio(core: State<'_, Shared>) {
    match sysaudio::permission() {
        "denied" => {
            #[cfg(target_os = "macos")]
            let _ = std::process::Command::new("open")
                .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture")
                .spawn();
        }
        // macOS asks the first time the computer's sound is listened to: listen
        // until the question is answered (a minute at most), then let go.
        // Not while a call records, which is listening already.
        "unknown" if core.meeting.lock().is_none() => {
            std::thread::spawn(|| {
                let sys = sysaudio::SystemAudio::start();
                for _ in 0..120 {
                    if sysaudio::permission() != "unknown" {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(500));
                }
                diag::log(&format!("System Audio Recording asked: {}", sysaudio::permission()));
                drop(sys);
            });
        }
        _ => {}
    }
}

/// macOS: whether CommaBird may watch keys and paste (never prompts).
#[tauri::command]
fn accessibility_granted() -> bool {
    paste::accessibility_ok(false)
}

/// macOS: shows the system prompt and opens the Accessibility list.
#[tauri::command]
fn open_accessibility_settings() {
    let _ = paste::accessibility_ok(true);
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open")
        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
        .spawn();
}

/// Why Apple's speech engine can't take a dictation, if it can't. A missing
/// language model is fine: it downloads on first use.
fn apple_speech_problem(language: &str) -> Option<&'static str> {
    match apple_ai::speech_status(language) {
        apple_ai::SpeechStatus::Unsupported => Some("Apple speech needs macOS 26 or later"),
        apple_ai::SpeechStatus::Language => Some("Apple speech doesn't support this language"),
        _ => None,
    }
}

#[tauri::command]
fn apple_speech_status(language: String) -> apple_ai::SpeechStatus {
    apple_ai::speech_status(&language)
}

#[tauri::command]
async fn apple_speech_prepare(language: String) -> bool {
    apple_ai::speech_prepare(language).await
}

#[tauri::command]
fn open_apple_intelligence_settings() {
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg("x-apple.systempreferences:com.apple.Siri-Settings.extension").spawn();
}

/// Ends CommaBird at once, without running C++ static destructors. On a Mac,
/// ggml's Metal code aborts in one of them, so every quit and every
/// update ended in "CommaBird quit unexpectedly" (SIGABRT in exit()) even though
/// nothing was wrong. Everything CommaBird keeps is already on disk by then.
#[cfg(target_os = "macos")]
fn exit_now(code: i32) -> ! {
    extern "C" {
        fn _exit(code: i32) -> !;
    }
    unsafe { _exit(code) }
}
