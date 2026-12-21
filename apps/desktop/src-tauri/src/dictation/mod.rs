//! Dictation from hotkey down to the finished history entry.

mod chunks;
mod delivery;
mod listening;
mod replay;
#[cfg(all(windows, test))]
mod windows_test;

pub(super) use delivery::paste_missed;
pub(super) use listening::hearing_check;
pub(super) use replay::replay;
use delivery::{fit_read, watch_for_fixes};

use self::chunks::{finish_typing, spawn_chunker, stitch};
use self::listening::{ask_for, floor_of, learn_room, listen_apart, recent_writing, remembered_floor, usual_language, whole_to_send, Listened};
use super::{apple_speech_problem, keep_audio, record, save_history, show_main, Shared};
use crate::{apppick, audio, config, context, diag, dictaudio, dsp, edits, frontapp, games, hearing, ignore, keylogic, keys, local, outmute, paste, pill, pipeline, singlekey, sysaudio, textflow};
use config::NativeConfig;
use crate::{cliptx::Receipt, destination::Destination, history::Entry};
use parking_lot::Mutex;
use serde::Serialize;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

/// Pieces of a long dictation already sent for transcription while the user
/// keeps talking, so only the last few seconds are left when they stop.
#[derive(Default)]
struct Chunks {
    /// Stop accepting new work when the mic closes, even if VAD is still running.
    closed: bool,
    preview: Option<tauri::async_runtime::JoinHandle<()>>,
    /// Sample offset (at the mic's rate) where the next piece starts.
    cut: usize,
    pieces: Vec<tauri::async_runtime::JoinHandle<Result<String, pipeline::PipelineError>>>,
    /// Finished pieces' text, for the live preview.
    texts: Vec<Option<String>>,
    /// Names and terms near the cursor, read when recording started.
    words: Vec<String>,
    /// Text just before the cursor, so the dictation fits the sentence.
    before: Option<String>,
    /// Words that keep their capital when fitted mid-sentence.
    keep: Vec<String>,
    /// The text before the cursor the dictation was fitted to, read again
    /// just before its first words were typed (None inside: unreadable).
    /// Unset until live typing types something; then the end uses the same.
    fit_before: Option<Option<String>>,
    /// The app in front when recording started.
    start_app: Option<frontapp::FrontApp>,
    /// Live typing: the index of the next piece to queue (pieces are typed
    /// strictly in order), and whether one was queued yet.
    next_type: usize,
    queued: bool,
    /// Live typing: mends the punctuation where pieces meet, holding each
    /// piece's end punctuation back until the next one shows what it was.
    joiner: textflow::Joiner,
    /// What live typing actually pasted into the app, and how many pieces
    /// that covers. Only pieces whose paste went through count.
    typed: String,
    typed_pieces: usize,
    /// Live typing couldn't paste (e.g. Alt held to talk): the words show in
    /// the pill instead and are typed at the end.
    live_paused: bool,
    /// Every piece's words once stitched, in order (for what wasn't typed).
    parts: Vec<String>,
    /// The room's background level, learned while recording (0 = not yet).
    floor: f32,
    /// The dictation was cancelled: type nothing, send nothing more.
    cancelled: bool,
    /// Pieces skipped as silent, for the diagnostics log.
    skipped: usize,
    /// A little of this person's last dictations: the alphabet they dictate
    /// in, to judge a piece nobody clearly talked in before anything was said.
    usual: Option<String>,
    /// The dictation's language, when Settings leave it to the speech model:
    /// settled by its first real stretch of talking (see hearing::Tongue).
    tongue: Arc<hearing::Tongue>,
    /// Talking heard so far in the pieces: the voice detector's count, or
    /// the time above the room's noise where the detector couldn't run.
    heard_ms: u32,
    typer: Option<std::sync::mpsc::Sender<(usize, String, bool)>>,
    // Closing the queue stops new pastes. Keep the handle until a paste
    // already sent to the app has been accounted for.
    typing: Option<std::thread::JoinHandle<()>>,
}

/// Start sending pieces once this much speech is pending, at a pause.
const CHUNK_MIN_S: f32 = 10.0;
/// Split even without a clear pause once a piece gets this long.
const CHUNK_FORCE_S: f32 = 40.0;
/// With live typing, pieces are shorter so words show up sooner.
const LIVE_MIN_S: f32 = 3.5;
const LIVE_FORCE_S: f32 = 15.0;

/// Holding the hotkey at least this long means push-to-talk: letting go sends.
const HOLD_THRESHOLD: Duration = Duration::from_millis(380);
/// Anything shorter is treated as an accidental tap.
const MIN_RECORDING_MS: u64 = 300;
/// If even the loudest moment is below this, the mic heard nothing at all.
/// Kept very low: quiet mics and soft voices are normal.
const DEAD_MIC_RMS: f32 = 0.0005;

/// One immutable choice of microphone, provider, language and behavior for
/// every piece, the preview, the retry of the whole audio and the final paste.
pub(super) struct Session {
    id: u64,
    cfg: NativeConfig,
    prefs: config::Prefs,
    command: bool,
    game_chat: bool,
    target: Destination,
    receipt: Arc<Receipt>,
    chunks: Arc<Mutex<Chunks>>,
}

pub(super) enum Phase {
    Idle,
    Starting,
    Recording { rec: audio::Recording, started: Instant, session: Arc<Session> },
    Processing,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct PhaseEvent {
    phase: &'static str,
    message: Option<String>,
}

fn emit_phase(app: &AppHandle, phase: &'static str, message: Option<String>) {
    let ev = PhaseEvent { phase, message };
    let _ = app.emit("dictation", ev);
}

// ---- dictation -------------------------------------------------------------

fn start(app: &AppHandle, core: &Shared) -> bool {
    start_as(app, core, false)
}

/// Starts a dictation; `force_command` starts command mode whether or not
/// Shift is held (a double-tap of the hotkey).
fn start_as(app: &AppHandle, core: &Shared, force_command: bool) -> bool {
    // Hotkey, tray and UI can race while the microphone opens. Only the
    // caller that reserved Idle may start recording or change the pill.
    {
        let mut phase = core.phase.lock();
        if !matches!(*phase, Phase::Idle) {
            return false;
        }
        *phase = Phase::Starting;
    }
    let started = begin(app, core, force_command);
    if !started {
        *core.phase.lock() = Phase::Idle;
    }
    started
}

fn begin(app: &AppHandle, core: &Shared, force_command: bool) -> bool {
    let target = Destination::capture();
    let game_chat = games::chat();
    pill::set_quiet(game_chat);
    let (cfg, prefs) = {
        let s = core.stored.lock();
        (s.config.clone(), s.prefs.clone())
    };
    if let Some(missing) = missing_key(&cfg) {
        let msg = format!("Add your {missing} key to start");
        pill::show(app, "error", Some(msg.clone()), prefs.sounds);
        pill::hide_after(app, Duration::from_millis(2600));
        show_main(app);
        emit_phase(app, "error", Some(msg));
        return false;
    }
    if cfg.stt.api == "apple" && apple_speech_problem(&cfg.language).is_some() {
        let msg = apple_speech_problem(&cfg.language).unwrap_or_default().to_string();
        pill::show(app, "error", Some(msg.clone()), prefs.sounds);
        pill::hide_after(app, Duration::from_millis(2600));
        show_main(app);
        emit_phase(app, "error", Some(msg));
        return false;
    }
    if cfg.stt.api == "local" && !local::is_downloaded(&cfg.stt.model) {
        let msg = "Download the offline model in Voice & AI first".to_string();
        pill::show(app, "error", Some(msg.clone()), prefs.sounds);
        pill::hide_after(app, Duration::from_millis(2600));
        show_main(app);
        emit_phase(app, "error", Some(msg));
        return false;
    }

    if let Some(test) = core.mic_test.lock().take() {
        drop(test.finish());
    }
    // Shift + hotkey = command mode, unless Shift is part of the hotkey itself.
    let command = !game_chat && prefs.command_mode && (force_command || (!prefs.hotkey.contains("Shift") && paste::shift_held()));
    pill::show(app, "recording", command.then(|| "command".to_string()), prefs.sounds);
    emit_phase(app, "recording", None);
    pipeline::warm_up(&cfg);

    // A video on the speakers reaches the mic too: its sound is taken out of
    // the mic where the computer's sound can be heard without asking. Not
    // while a call records, which has the computer's sound already (a Mac
    // has one tap to share), and not when it's muted anyway.
    let in_call = core.meeting.lock().is_some();
    // Muting during a recorded call would cut the call's sound for you.
    let mute = prefs.mute_while_dictating && !in_call;
    let hear_computer = sysaudio::allowed() && !in_call && !mute;
    match audio::Recording::start_without_speakers(&prefs.mic, hear_computer) {
        Ok(rec) => {
            let keep = cfg.dictionary.clone();
            let floor = remembered_floor(&prefs.mic);
            let usual = recent_writing(core);
            let tongue = Arc::new(hearing::Tongue::new(usual_language(core)));
            let chunks = Arc::new(Mutex::new(Chunks { keep, floor, usual, tongue, ..Default::default() }));
            let id = rec.id();
            let started = Instant::now();
            let session = Arc::new(Session { id, cfg, prefs, command, game_chat, chunks: chunks.clone(), target, receipt: Arc::default() });
            let (cfg, prefs) = (&session.cfg, &session.prefs);
            // Which app, and the words near the cursor, read off the main path.
            {
                let chunks = chunks.clone();
                let read_screen = prefs.screen_context && !game_chat;
                let target = session.target.clone();
                std::thread::spawn(move || {
                    if !target.same_window() { return; }
                    let front = frontapp::current();
                    if !target.same_window() { return; }
                    chunks.lock().start_app = front.clone();
                    // CommaBird's own window (the "Try it here" box) holds CommaBird's
                    // words, not the person's: as hints they made the speech
                    // check throw away what was said there.
                    let own = front.as_ref().is_some_and(frontapp::is_own_window);
                    let read_screen = read_screen && !own;
                    let near = if read_screen { context::nearby() } else { context::Nearby::default() };
                    if read_screen {
                        let why = if near.before.is_none() { format!(" ({})", context::last_miss()) } else { String::new() };
                        diag::log(&format!("screen at start: {}{why}", context::spot(near.before.as_deref()).name()));
                    } else if own {
                        diag::log("dictating into CommaBird's own window: screen not read");
                    }
                    if !target.current() { return; }
                    let mut c = chunks.lock();
                    if c.closed { return; }
                    c.keep.extend(near.words.iter().cloned());
                    c.words = near.words;
                    c.before = near.before;
                });
            }
            if pipeline::supports_chunks(cfg) {
                let live = prefs.live_typing && !command && !game_chat;
                if live {
                    delivery::spawn_typer(&session);
                }
                let preview = prefs.live_preview && !command && !game_chat;
                diag::log(&format!("dictation started: hotkey {}, type as you talk {live}, preview {preview}", prefs.hotkey));
            } else {
                diag::log(&format!("dictation started: hotkey {}, sent whole", prefs.hotkey));
            }
            singlekey::set_active(true);
            let _ = app.global_shortcut().register(core.escape);
            *core.phase.lock() = Phase::Recording { rec, started, session: session.clone() };
            if mute {
                mute_while_recording(core.clone(), id, session.prefs.sounds);
            }
            if pipeline::supports_chunks(&session.cfg) {
                spawn_chunker(app.clone(), core.clone(), session);
            }
            spawn_level_meter(app.clone(), core.clone(), id);
            true
        }
        Err(msg) => {
            pill::show(app, "error", Some(msg.clone()), false);
            pill::hide_after(app, Duration::from_millis(3200));
            emit_phase(app, "error", Some(msg));
            false
        }
    }
}

/// "Mute while dictating": mutes the computer's sound while recording `id`
/// goes on. With sounds on it waits for the start chime to finish playing,
/// which the mute would cut off.
fn mute_while_recording(core: Shared, id: u64, chime: bool) {
    std::thread::spawn(move || {
        if chime {
            std::thread::sleep(Duration::from_millis(300));
        }
        // Holding `silenced` while checking the phase: a stop that comes in
        // between waits for the mute and then puts it back.
        let mut silenced = core.silenced.lock();
        let recording = matches!(&*core.phase.lock(), Phase::Recording { rec, .. } if rec.id() == id);
        if recording && silenced.is_none() {
            *silenced = outmute::silence(&core.mute_marker);
        }
    });
}

fn spawn_level_meter(app: AppHandle, core: Shared, id: u64) {
    std::thread::spawn(move || loop {
        match &*core.phase.lock() {
            Phase::Recording { rec, .. } if rec.id() == id => {
                let _ = app.emit_to("pill", "pill:level", rec.level());
            }
            _ => break,
        }
        std::thread::sleep(Duration::from_millis(33));
    });
}

/// Where the time from key-up to typed text went, for the decision log.
struct Timings {
    start: Instant,
    last: Instant,
    steps: Vec<(&'static str, u128)>,
}

impl Timings {
    fn new(start: Instant) -> Self {
        Timings { start, last: start, steps: Vec::with_capacity(6) }
    }

    /// The step that just ended.
    fn mark(&mut self, step: &'static str) {
        let now = Instant::now();
        self.steps.push((step, now.duration_since(self.last).as_millis()));
        self.last = now;
    }

    fn log(&self) {
        let steps: Vec<String> = self.steps.iter().map(|(step, ms)| format!("{step} {ms}")).collect();
        diag::log(&format!("timing in ms from key-up: {}; total {}", steps.join(", "), self.start.elapsed().as_millis()));
    }
}

fn take_recording(app: &AppHandle, core: &Shared, cancel: bool) -> Option<(audio::Recording, Instant, Arc<Session>)> {
    let mut phase = core.phase.lock();
    let Phase::Recording { session, .. } = &*phase else { return None };
    // The chunker's last poll may still be checking audio. Close admissions
    // before moving the microphone, so stitch owns a stable list of pieces.
    session.chunks.lock().close(cancel);
    let prev = std::mem::replace(&mut *phase, Phase::Processing);
    drop(phase);
    // The computer's sound comes back the moment recording ends, before the
    // stop chime.
    if let Some(s) = core.silenced.lock().take() {
        outmute::restore(&s, &core.mute_marker);
    }
    singlekey::set_active(false);
    let _ = app.global_shortcut().unregister(core.escape);
    match prev {
        Phase::Recording { rec, started, session } => Some((rec, started, session)),
        _ => None,
    }
}

pub(super) fn cancel(app: &AppHandle, core: &Shared) {
    if let Some((rec, started, _)) = take_recording(app, core, true) {
        diag::log(&format!("dictation cancelled after {} ms", started.elapsed().as_millis()));
        std::thread::spawn(move || drop(rec.finish()));
        pill::show(app, "cancelled", None, false);
        pill::hide_after(app, Duration::from_millis(500));
        emit_phase(app, "idle", None);
        *core.phase.lock() = Phase::Idle;
    }
}

fn stop(app: &AppHandle, core: &Shared) {
    let Some((rec, started, session)) = take_recording(app, core, false) else { return };
    diag::log(&format!("dictation stopped after {} ms", started.elapsed().as_millis()));
    let (cfg, prefs, chunks) = (session.cfg.clone(), session.prefs.clone(), session.chunks.clone());
    let (command, game_chat) = (session.command, session.game_chat);
    pill::show(app, "processing", None, prefs.sounds);
    emit_phase(app, "processing", None);

    let app = app.clone();
    let core = core.clone();
    tauri::async_runtime::spawn(async move {
        let stopped_at = Instant::now();
        let captured = tauri::async_runtime::spawn_blocking(move || rec.finish()).await;
        let finish = |core: &Shared| {
            // Includes early exits on a bad recording or silent mic.
            chunks.lock().close(true);
            *core.phase.lock() = Phase::Idle;
        };

        let captured = match captured {
            Ok(c) => c,
            Err(_) => {
                fail(&app, "Recording failed. Try again.".into());
                return finish(&core);
            }
        };
        let mut times = Timings::new(stopped_at);
        times.mark("recording closed");
        if captured.duration_ms < MIN_RECORDING_MS {
            pill::show(&app, "hint", Some("Hold the hotkey and talk, or tap it to start".into()), false);
            pill::hide_after(&app, Duration::from_millis(1800));
            emit_phase(&app, "idle", None);
            return finish(&core);
        }
        if captured.peak_level < DEAD_MIC_RMS {
            fail(&app, "Didn't hear anything. Check your microphone.".into());
            return finish(&core);
        }
        // Held the hotkey and said nothing: don't send silence, which the
        // speech model fills with the dictionary words it was given.
        let (floor, own_floor) = floor_of(&captured, &prefs.mic);
        learn_room(&captured, own_floor, &prefs.mic);
        let voiced = dsp::voiced_ms(&captured.raw, captured.rate, floor);
        if voiced < dsp::MIN_TALK_MS && chunks.lock().pieces.is_empty() {
            diag::log(&format!("nothing said: {voiced} ms above the room's noise in {} ms (floor {floor:.5}), not sent", captured.duration_ms));
            nothing_heard(&app);
            return finish(&core);
        }

        let (words, front, before, keep, typer_idle) = {
            let c = chunks.lock();
            // Key-up closed the queue. Only a previously queued shortcut
            // can still be in flight.
            let typer_idle = !c.queued;
            (c.words.clone(), c.start_app.clone(), c.before.clone(), c.keep.clone(), typer_idle)
        };
        // The screen is read again for fitting the words in while they're on
        // their way, not after: nothing is typed in between. (When live
        // typing types after all, its own read decides and this one is unused.)
        let early_fit = (!command && !game_chat && before.is_some() && typer_idle)
            .then(|| {
                let target = session.target.clone();
                tauri::async_runtime::spawn_blocking(move || fit_read(&target, true))
            });
        // Sent whole (no pieces): heard by CommaBird's own ears first, as every
        // piece is (see hearing.rs). What they call quiet is never sent;
        // otherwise only the talking goes out, without the quiet around it.
        let whole = chunks.lock().pieces.is_empty();
        let mut whole_heard = None;
        if whole {
            match whole_to_send(&captured, floor, None).await {
                Some(heard) => whole_heard = Some(heard),
                None => {
                    nothing_heard(&app);
                    return finish(&core);
                }
            }
        }
        // A short sound, or one the voice detector doesn't call talking (a
        // click, a cough, a hum): sent without the spelling hints, which a
        // speech model reads back on such audio.
        let hinted = whole_heard.as_ref().is_none_or(|h| h.verdict.hinted());
        let cfg = if hinted {
            pipeline::with_words(&cfg, &words)
        } else {
            let h = whole_heard.as_ref().expect("judged above");
            diag::log(&format!("sent bare (no hints), {:?}: {} in {} ms", h.verdict, h.ears.describe(), captured.duration_ms));
            pipeline::without_hints(&cfg)
        };
        let (tongue, usual) = {
            let c = chunks.lock();
            (c.tongue.clone(), c.usual.clone())
        };
        times.mark("checks");
        let app_name = front.as_ref().map(|a| a.name.clone());
        let app_id = front.as_ref().map(|a| a.id.clone());
        let mut used_style: Option<String> = None;
        let live_chunks = chunks.clone();

        let result = if command {
            // Copy the selection first, while the user's app still has it selected.
            let target = session.target.clone();
            let selection = tauri::async_runtime::spawn_blocking(move || paste::selected_text(|| target.current())).await.ok().flatten();
            let raw = match stitch(chunks.clone(), &captured, &cfg).await {
                Some(raw) => Ok(raw),
                None => match whole_to_send(&captured, floor, whole_heard.take()).await {
                    Some(Listened { ears, verdict, wav }) => {
                        let wcfg = if verdict.hinted() { cfg.clone() } else { pipeline::without_hints(&cfg) };
                        let said = if verdict.hinted() { None } else { usual.as_deref() };
                        pipeline::transcribe_after(wav, &wcfg, &ask_for(ears, verdict, None, said, &tongue)).await
                    }
                    None => Err(pipeline::PipelineError::no_speech()),
                },
            };
            match raw {
                Ok(raw) => pipeline::command(&raw, selection.as_deref(), &cfg)
                    .await
                    .map(|text| pipeline::Output { raw, text }),
                Err(e) => Err(e),
            }
        } else {
            let style = if game_chat { Some("casual".to_string()) } else { front.as_ref().and_then(|a| style_for(&prefs, a)) };
            used_style = Some(style.clone().unwrap_or_else(|| cfg.default_style.clone()));
            let dcfg = match &style {
                Some(st) => pipeline::styled(&cfg, st),
                None => cfg.clone(),
            };
            crate::diagnostics::selection(&dcfg);
            // Safety net: if the pieces add up to far fewer words than the
            // talking in the recording, one went missing. Transcribe the
            // whole recording instead of typing half of what was said.
            // `partial`: what the pieces did hear, then.
            let (stitched, partial) = match stitch(chunks.clone(), &captured, &dcfg).await {
                Some(raw) => {
                    // The talking as the voice detector counted it, piece by
                    // piece, when that is less than the time above the
                    // room's noise (a fan, music and typing are loud too).
                    let talk = voiced.min(chunks.lock().heard_ms);
                    let missing = captured.duration_ms < 10 * 60 * 1000 && textflow::looks_incomplete(&raw, talk);
                    diag::log(&format!(
                        "stitched {} words from {} ms of talking ({} ms above the room's noise, {} ms recorded, floor {:.5}){}",
                        textflow::word_count(&raw),
                        talk,
                        voiced,
                        captured.duration_ms,
                        floor,
                        if missing { ": looks incomplete, transcribing the whole recording" } else { "" }
                    ));
                    if missing { (None, Some(raw)) } else { (Some(raw), None) }
                }
                None => (None, None),
            };
            match stitched {
                Some(raw) => match snippet_for(&prefs, &raw) {
                    Some(text) => Ok(pipeline::Output { raw, text }),
                    None => pipeline::polish(raw, &dcfg).await,
                },
                // The whole recording, heard the way a piece is: never the
                // quiet around the talking, and hints only for clear talking.
                None => match whole_to_send(&captured, floor, whole_heard.take()).await {
                    Some(Listened { ears, verdict, wav }) => {
                        // A whole-recording retry can contain words missing
                        // from the pieces. They no longer give a reliable tail.
                        chunks.lock().parts.clear();
                        let wcfg = if verdict.hinted() { dcfg.clone() } else { pipeline::without_hints(&dcfg) };
                        let said = if verdict.hinted() { None } else { usual.as_deref() };
                        pipeline::run(wav, &wcfg, &ask_for(ears, verdict, None, said, &tongue)).await
                    }
                    // Nobody talking in the recording as a whole: what the
                    // pieces heard stands.
                    None => match partial {
                        Some(raw) => pipeline::polish(raw, &dcfg).await,
                        None => Err(pipeline::PipelineError::no_speech()),
                    },
                },
            }
            .map(|mut out| {
                if let Some(text) = snippet_for(&prefs, &out.raw).or_else(|| snippet_for(&prefs, &out.text)) {
                    out.text = text;
                }
                out
            })
        };
        times.mark("speech and cleanup");
        // Let live typing finish what it was typing before touching the text.
        let (typed, typed_pieces) = finish_typing(&live_chunks).await;
        let untyped = {
            let c = live_chunks.lock();
            (!c.parts.is_empty()).then(|| textflow::untyped_after(&c.parts, typed_pieces))
        };

        if let Ok(out) = &result {
            if typed.is_empty() && textflow::is_prompt_echo(&out.raw, &cfg.dictionary, Some(voiced)) {
                diag::log(&format!("transcript was only dictionary words with {voiced} ms of talking: dropped"));
                nothing_heard(&app);
                return finish(&core);
            }
            if !command && !game_chat && typed.is_empty() && edits::is_undo(&out.raw) {
                let target = session.target.clone();
                let r = tauri::async_runtime::spawn_blocking(move || edits::undo(&target))
                    .await
                    .unwrap_or_else(|_| Err("Nothing to take back".into()));
                match r {
                    Ok(_) => {
                        pill::show(&app, "done", None, false);
                        pill::hide_after(&app, Duration::from_millis(650));
                    }
                    Err(msg) => {
                        pill::show(&app, "hint", Some(msg), false);
                        pill::hide_after(&app, Duration::from_millis(1800));
                    }
                }
                emit_phase(&app, "idle", None);
                return finish(&core);
            }
        }

        match result {
            Ok(out) if game_chat => {
                let line = games::chat_line(&out.text);
                let send = prefs.game_chat_send;
                let to_type = line.clone();
                let target = session.target.clone();
                let typed = tauri::async_runtime::spawn_blocking(move || paste::game_chat(&to_type, send, &target))
                    .await.unwrap_or(false);
                edits::forget();
                times.mark("typed");
                times.log();
                let latency = stopped_at.elapsed().as_millis() as u64;
                let mut entry = Entry::new(line, out.raw, captured.duration_ms, latency, None);
                entry.app = app_name;
                entry.app_id = app_id;
                entry.style = Some("casual".into());
                entry.lang = tongue.spoken();
                if typed {
                    pill::show(&app, "done", None, false);
                    pill::hide_after(&app, Duration::from_millis(200));
                } else {
                    diag::log("game chat interrupted, kept the line in History");
                    delivery::fallback(&app, &entry.text, &session.receipt);
                }
                keep_audio(&core, &prefs, &mut entry, &captured.wav);
                record(&app, &core, entry);
                emit_phase(&app, "idle", None);
            }
            Ok(out) => {
                // Fit the text to the sentence it lands in, unless the person
                // switched apps (then the screen we read is somewhere else).
                let same_app = session.target.same_window();
                let fitted = if command || !same_app {
                    out.text.clone()
                } else {
                    // Live typing already fitted the first words: the end
                    // must match. Otherwise look at the screen again now.
                    let decided = live_chunks.lock().fit_before.clone();
                    let now = match (decided, early_fit) {
                        (Some(now), _) => now,
                        (None, Some(read)) => read.await.ok().flatten(),
                        (None, None) => {
                            let read_before = before.is_some();
                            let target = session.target.clone();
                            tauri::async_runtime::spawn_blocking(move || fit_read(&target, read_before)).await.ok().flatten()
                        }
                    };
                    context::fit(&out.text, now.as_deref(), &keep)
                };
                times.mark("screen");
                let text = with_trailing_space(&fitted, prefs.trailing_space && !command);
                let inserting = session.clone();
                let result = tauri::async_runtime::spawn_blocking(move || delivery::insert(&inserting, &typed, &text, untyped.as_deref())).await;
                let inserted = result.unwrap_or_else(|_| Err("The typing task stopped.".into()));
                edits::delivered(inserted.as_deref().ok(), &session.target, &session.receipt, command);
                times.mark("typed");
                times.log();
                let latency = stopped_at.elapsed().as_millis() as u64;
                let mut entry = Entry::new(out.text, out.raw, captured.duration_ms, latency, None);
                entry.app = app_name;
                entry.app_id = app_id;
                entry.style = used_style.filter(|s| !s.is_empty());
                entry.command = command.then_some(true);
                entry.lang = tongue.spoken();
                if let Err(reason) = &inserted {
                    diag::log(&format!("dictation left in History: {reason}"));
                    delivery::fallback(&app, &entry.text, &session.receipt);
                } else {
                    let _ = session.receipt.entry_id.set(entry.id.clone());
                    crate::diagnostics::observe("dictation delivery finished");
                    pill::show(&app, "done", None, false);
                    pill::hide_after(&app, Duration::from_millis(650));
                }
                keep_audio(&core, &prefs, &mut entry, &captured.wav);
                if let Ok(in_app) = inserted {
                    if !command && prefs.learn_fixes && prefs.screen_context {
                        watch_for_fixes(&app, &core, in_app, session.target.clone(), session.receipt.clone(), entry.id.clone());
                    }
                }
                record(&app, &core, entry);
                emit_phase(&app, "idle", None);
            }
            Err(e) => {
                let mut entry = Entry::new(String::new(), String::new(), captured.duration_ms, 0, Some(e.message.clone()));
                entry.latency_ms = None;
                entry.app = app_name;
                entry.app_id = app_id;
                // A provider failure must respect the recording preference too.
                keep_audio(&core, &prefs, &mut entry, &captured.wav);
                record(&app, &core, entry);
                fail(&app, e.message);
            }
        }
        finish(&core);
    });
}

/// The style for this app: the user's own rule, else CommaBird's guess.
fn style_for(prefs: &config::Prefs, app: &frontapp::FrontApp) -> Option<String> {
    if !prefs.per_app_style {
        return None;
    }
    if let Some(rule) = prefs.app_styles.iter().find(|r| r.app == app.id) {
        return (rule.style != "default").then(|| rule.style.clone());
    }
    frontapp::default_style(app).map(str::to_string)
}

/// The snippet whose trigger is exactly what was said, if any.
fn snippet_for(prefs: &config::Prefs, said: &str) -> Option<String> {
    let said = pipeline::normalize(said);
    if said.is_empty() {
        return None;
    }
    prefs
        .snippets
        .iter()
        .find(|s| !s.trigger.trim().is_empty() && pipeline::normalize(&s.trigger) == said)
        .map(|s| s.text.clone())
}

/// Nothing was said: a quiet hint, no error and no history entry.
fn nothing_heard(app: &AppHandle) {
    diag::log("dictation without speech");
    pill::show(app, "hint", Some("Didn't hear anything".into()), false);
    pill::hide_after(app, Duration::from_millis(1400));
    emit_phase(app, "idle", None);
}

fn fail(app: &AppHandle, msg: String) {
    diag::log("dictation failed");
    pill::show(app, "error", Some(msg.clone()), false);
    pill::hide_after(app, Duration::from_millis(3400));
    emit_phase(app, "error", Some(msg));
}

fn missing_key(cfg: &NativeConfig) -> Option<&'static str> {
    let name = |id: &str| match id {
        "groq" => "Groq",
        "openai" => "OpenAI",
        "gemini" => "Gemini",
        "deepgram" => "Deepgram",
        "openrouter" => "OpenRouter",
        _ => "API",
    };
    if !matches!(cfg.stt.provider.as_str(), "custom" | "local" | "apple") && keys::get(&cfg.stt.provider).is_none() {
        return Some(name(&cfg.stt.provider));
    }
    None
}

pub(super) fn toggle(app: &AppHandle, core: &Shared) {
    let recording = matches!(*core.phase.lock(), Phase::Recording { .. });
    if recording {
        diag::log("stop button or tray: stop");
        stop(app, core);
    } else {
        start(app, core);
    }
}

pub(super) fn on_hotkey(app: &AppHandle, core: &Shared, shortcut: &Shortcut, state: ShortcutState) {
    if shortcut == &core.escape {
        if state == ShortcutState::Pressed {
            if apppick::picking() {
                apppick::cancel();
            } else {
                diag::log("Esc: cancel");
                cancel(app, core);
            }
        }
        return;
    }
    // The Shift variant of a combo lands here too; start() sees Shift held.
    if core.hotkey_paused.load(Ordering::Relaxed) {
        return;
    }
    on_main_key(app, core, state == ShortcutState::Pressed);
}

/// The dictation key went down (`pressed`) or up. Shared by key combos and
/// single-key hotkeys.
pub(super) fn on_main_key(app: &AppHandle, core: &Shared, pressed: bool) {
    if pressed {
        let mut press = core.press.lock();
        if press.is_some() {
            return; // key repeat
        }
        // The hold counts from here: starting can take a moment (the mic,
        // the screen), and a key let go of meanwhile is still a hold.
        let at = Instant::now();
        let recording = matches!(*core.phase.lock(), Phase::Recording { .. });
        // In a game with game mode on pause, CommaBird stays out of the way.
        if !recording && games::paused() {
            return;
        }
        // And in apps on the ignore list (looked at again, in case the
        // person switched apps a moment ago).
        if !recording {
            let list = core.stored.lock().prefs.ignored_apps.clone();
            if let Some(name) = ignore::check_now(&list) {
                diag::log(&format!("hotkey in {name}, which CommaBird ignores: nothing to do"));
                return;
            }
        }
        let started = if recording && double_tapped(core) {
            diag::log("hotkey tapped twice: command mode");
            restart_as_command(app, core)
        } else if recording {
            diag::log("hotkey pressed while dictating: stop");
            stop(app, core);
            false
        } else {
            start(app, core)
        };
        *press = Some((at, started));
    } else {
        let press = core.press.lock().take();
        if let Some((at, started)) = press {
            if started && at.elapsed() >= HOLD_THRESHOLD {
                diag::log(&format!("hotkey let go after holding {} ms: stop", at.elapsed().as_millis()));
                stop(app, core);
            }
        }
    }
}

/// The hotkey went down again just after a tap started a dictation: the
/// person double-tapped, which opens command mode (when it's on).
fn double_tapped(core: &Shared) -> bool {
    match &*core.phase.lock() {
        Phase::Recording { started, session, .. } => {
            keylogic::is_double_tap(started.elapsed(), session.prefs.command_mode && !session.command && !session.game_chat)
        }
        _ => false,
    }
}

/// Throws away the dictation the first tap started (nobody talks in the
/// quarter second between two taps) and starts command mode instead.
fn restart_as_command(app: &AppHandle, core: &Shared) -> bool {
    if let Some((rec, _, _)) = take_recording(app, core, true) {
        std::thread::spawn(move || drop(rec.finish()));
        *core.phase.lock() = Phase::Idle;
    }
    start_as(app, core, true)
}

/// A single-key modifier hotkey was used as part of a shortcut (Right Ctrl+C):
/// undo the recording that press started.
pub(super) fn on_chord(app: &AppHandle, core: &Shared) {
    let started = core.press.lock().take().map(|(_, s)| s).unwrap_or(false);
    if started {
        diag::log("hotkey used for a shortcut just after it started a dictation: thrown away");
        if let Some((rec, _, _)) = take_recording(app, core, true) {
            std::thread::spawn(move || drop(rec.finish()));
            pill::hide_after(app, Duration::from_millis(0));
            emit_phase(app, "idle", None);
            *core.phase.lock() = Phase::Idle;
        }
    }
}

/// Adds one space after a dictation so back-to-back dictations don't run
/// together. Skipped when the text already ends in a space or new line.
fn with_trailing_space(text: &str, on: bool) -> String {
    if on && !text.is_empty() && !text.ends_with(char::is_whitespace) {
        format!("{text} ")
    } else {
        text.to_string()
    }
}

/// Try again: sends a kept dictation through speech to text and cleanup
/// once more, with today's settings and the style it was made with, and
/// puts the result in its History entry (and on the clipboard). Nothing is
/// typed into any app.
pub(super) async fn retry(core: Shared, id: String) -> Result<Entry, String> {
    let entry = core.history.lock().iter().find(|e| e.id == id).cloned().ok_or("That dictation is gone from History.")?;
    if entry.command == Some(true) {
        return Err("Commands can't be tried again: the text they worked on isn't kept.".into());
    }
    let dir = core.dictations_dir.clone();
    let wav = {
        let id = id.clone();
        tauri::async_runtime::spawn_blocking(move || dictaudio::read(&dir, &id)).await.map_err(|e| e.to_string())?
    }
    .ok_or("This dictation's audio is no longer kept.")?;
    let (cfg, prefs) = {
        let s = core.stored.lock();
        (s.config.clone(), s.prefs.clone())
    };
    if let Some(missing) = missing_key(&cfg) {
        return Err(format!("Add your {missing} key first."));
    }
    let cfg = match entry.style.as_deref() {
        Some(st) if !st.is_empty() => pipeline::styled(&cfg, st),
        _ => cfg,
    };
    let started = Instant::now();
    // Heard by CommaBird's own ears first, like the dictation itself: only its
    // talking goes out, and nothing when there is none.
    let pcm = dsp::wav_samples(&wav);
    let floor = dsp::noise_floor(&pcm, dsp::TARGET_RATE);
    let heard = listen_apart(&pcm, dsp::TARGET_RATE, floor, wav).await;
    if !heard.verdict.sent() {
        diag::log(&format!("try again: nobody talking in it ({})", heard.ears.describe()));
        return Err("Still didn't hear any words in it.".into());
    }
    let tongue = hearing::Tongue::new(usual_language(&core));
    let Listened { ears, verdict, wav } = heard;
    let cfg = if verdict.hinted() { cfg } else { pipeline::without_hints(&cfg) };
    let out = pipeline::run(wav, &cfg, &ask_for(ears, verdict, None, None, &tongue)).await.map_err(|e| e.message)?;
    let text = snippet_for(&prefs, &out.raw).unwrap_or(out.text);
    if text.trim().is_empty() {
        return Err("Still didn't hear any words in it.".into());
    }
    diag::log(&format!("try again: {} words in {} ms", textflow::word_count(&text), started.elapsed().as_millis()));
    let _ = paste::copy(&text);
    let mut h = core.history.lock();
    let e = h.iter_mut().find(|e| e.id == id).ok_or("That dictation is gone from History.")?;
    e.words = text.split_whitespace().count();
    e.text = text;
    e.raw = out.raw;
    e.error = None;
    e.latency_ms = Some(started.elapsed().as_millis() as u64);
    e.has_audio = Some(true);
    if let Some(lang) = tongue.spoken() {
        e.lang = Some(lang);
    }
    let updated = e.clone();
    save_history(&core, &h);
    Ok(updated)
}
