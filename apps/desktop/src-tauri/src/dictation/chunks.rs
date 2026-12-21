//! Live previews, ordered typing and stitching the recorded pieces.

use super::{Chunks, Phase, Session, Shared, CHUNK_FORCE_S, CHUNK_MIN_S, LIVE_FORCE_S, LIVE_MIN_S};
use super::listening::{ask_for, listen, listen_apart, listen_with, Listened};
use crate::{audio, config::NativeConfig, diag, dsp, pipeline, textflow};
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};

impl Chunks {
    /// Once closed, late replies belong only to the final transcript. On
    /// cancellation, discard even those replies.
    pub(super) fn close(&mut self, cancel: bool) {
        self.closed = true;
        self.typer = None;
        if let Some(task) = self.preview.take() {
            task.abort();
        }
        if cancel {
            self.cancelled = true;
            for piece in self.pieces.drain(..) {
                piece.abort();
            }
        }
    }

    fn accepts_preview(&self, cut: usize) -> bool {
        !self.closed && self.cut == cut
    }

    fn publish_preview(&self, cut: usize, tail: String, emit: impl FnOnce(String)) {
        if !self.accepts_preview(cut) {
            return;
        }
        let mut parts: Vec<_> = self.texts.iter().flatten().cloned().collect();
        parts.push(tail);
        emit(textflow::join_parts(&parts));
    }

    fn completed(&mut self, index: usize, text: String) {
        if self.cancelled {
            return;
        }
        let Some(slot) = self.texts.get_mut(index) else { return };
        *slot = Some(text);
        self.type_ready();
    }

    /// Types every finished piece that's next in line.
    fn type_ready(&mut self) {
        if self.closed {
            return;
        }
        while let Some(Some(t)) = self.texts.get(self.next_type) {
            let t = t.clone();
            self.next_type += 1;
            let Some(add) = self.joiner.push(&t) else { continue };
            // The first words are fitted to the sentence by the typer, which
            // looks at the screen again first.
            let first = !self.queued;
            if let Some(tx) = &self.typer {
                if tx.send((self.next_type, add, first)).is_ok() {
                    self.queued = true;
                }
            }
        }
    }
}

/// How often the live preview re-transcribes what's been said since the last piece.
const PREVIEW_EVERY: Duration = Duration::from_millis(3500);
/// The same for providers with tight request limits (Groq), whose minute
/// the real pieces need more.
const PREVIEW_EVERY_PACED: Duration = Duration::from_millis(7000);
/// The preview only looks at this much recent audio, to keep each call small.
const PREVIEW_MAX_S: f32 = 20.0;

/// While recording, sends finished phrases off for transcription at natural
/// pauses. Short dictations never reach CHUNK_MIN_S and are sent whole. With
/// `preview`, also re-transcribes the unsent tail every few seconds and shows
/// the words so far in the pill (with `live` typing, only once typing has had
/// to pause).
pub(super) fn spawn_chunker(app: AppHandle, core: Shared, session: Arc<Session>) {
    let (id, chunks, cfg) = (session.id, session.chunks.clone(), session.cfg.clone());
    let can_type = !session.command && !session.game_chat;
    let preview = session.prefs.live_preview && can_type;
    let live = session.prefs.live_typing && can_type;
    let (min_s, force_s) = if live { (LIVE_MIN_S, LIVE_FORCE_S) } else { (CHUNK_MIN_S, CHUNK_FORCE_S) };
    // With live typing, the preview only takes over if typing has to pause.
    let preview_on = Arc::new(AtomicBool::new(preview && !live));
    let mut preview_switched = false;
    let mut last_preview = Instant::now();
    let mut held_back = false;
    let preview_every = if pipeline::paced(&cfg) { PREVIEW_EVERY_PACED } else { PREVIEW_EVERY };
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(300));
        let (pending, rate, cut) = {
            let phase = core.phase.lock();
            match &*phase {
                Phase::Recording { rec, .. } if rec.id() == id => {
                    let cut = chunks.lock().cut;
                    (rec.samples_from(cut), rec.rate(), cut)
                }
                _ => break,
            }
        };
        let floor = {
            let mut c = chunks.lock();
            if c.closed { break; }
            c.floor = dsp::learn_floor(c.floor, &pending, rate);
            if preview && live && c.live_paused && !preview_switched {
                preview_switched = true;
                preview_on.store(true, Ordering::SeqCst);
            }
            c.floor
        };

        if preview_on.load(Ordering::Relaxed)
            && last_preview.elapsed() >= preview_every
            && pending.len() > rate as usize
            && pipeline::preview_ok(&cfg)
            && chunks.lock().preview.as_ref().is_none_or(|task| task.inner().is_finished())
        {
            last_preview = Instant::now();
            let keep = ((PREVIEW_MAX_S * rate as f32) as usize).min(pending.len());
            let tail = &pending[pending.len() - keep..];
            if dsp::heard_talking(tail, rate, floor) {
                let wav = audio::to_wav(tail, rate);
                let loud_ms = dsp::voiced_ms(tail, rate, floor);
                let mut c = chunks.lock();
                if c.closed { break; }
                let (mut cfg, app, chunks, on) = (cfg.clone(), app.clone(), chunks.clone(), preview_on.clone());
                c.preview = Some(tauri::async_runtime::spawn(async move {
                    // The pill only shows words for clear talking, heard in
                    // the dictation's language (else the person's usual one).
                    let heard = tauri::async_runtime::spawn_blocking(move || listen_with(loud_ms, true, wav)).await.ok().filter(|l| l.verdict.hinted());
                    let Some(heard) = heard else { return };
                    if !chunks.lock().accepts_preview(cut) { return; }
                    if cfg.language == "auto" {
                        let tongue = chunks.lock().tongue.clone();
                        if let Some(language) = tongue.settled().or_else(|| tongue.usual().map(str::to_string)) {
                            cfg.language = language;
                        }
                    }
                    match pipeline::preview(heard.wav, &cfg).await {
                        Ok(t) => {
                            // Serialize the check and publication with close(). The
                            // same cut also prevents repeating a piece that just landed.
                            chunks.lock().publish_preview(cut, t, |text| {
                                let _ = app.emit_to("pill", "pill:partial", text);
                            });
                        }
                        // Rate limited: stop previewing so real pieces aren't slowed.
                        Err(e) if e.code == 429 => on.store(false, Ordering::SeqCst),
                        Err(_) => {}
                    }
                }));
            }
        }

        let (at, speech) = match dsp::next_step(&pending, rate, min_s, force_s, floor) {
            dsp::Step::Wait => continue,
            dsp::Step::Cut { at, speech } => (at, speech),
        };
        let piece = &pending[..at];
        if !speech {
            // Nobody talking in this stretch (judged against the room's own
            // noise, so soft voices still count): skip it.
            let mut c = chunks.lock();
            if c.closed { break; }
            c.cut += at;
            c.skipped += 1;
            diag::log(&format!("chunk skipped as silent: {} ms, floor {:.5}, rms {:.5}", at as u64 * 1000 / rate as u64, floor, dsp::rms(piece)));
            continue;
        }
        // Within the provider's limits (Groq: 20 requests a minute), pieces
        // are spaced out; until one may go, it keeps growing.
        let piece_s = at as f32 / rate as f32;
        if !pipeline::piece_ok(&cfg, piece_s) {
            if !held_back {
                held_back = true;
                diag::log(&format!("piece held back to keep within {}'s limits ({piece_s:.1} s so far)", cfg.stt.provider));
            }
            continue;
        }
        held_back = false;
        // CommaBird's own ears first (see hearing.rs): what they call quiet is
        // never sent, so nothing can be made up for it. The breath before
        // the first word, sent "in case", came back as "はい" (Dec 14).
        let mut heard = listen(piece, rate, floor, audio::to_wav(piece, rate));
        heard.verdict = heard.ears.in_passing();
        let mut c = chunks.lock();
        if c.closed { break; }
        if !heard.verdict.sent() {
            c.cut += at;
            c.skipped += 1;
            diag::log(&format!("piece not sent, nobody talking in it: {} in {} ms", heard.ears.describe(), at as u64 * 1000 / rate as u64));
            continue;
        }
        c.heard_ms += heard.ears.detector_ms.unwrap_or(heard.ears.loud_ms);
        // The words just before this piece, when they're back already.
        let mut before = c.texts.last().cloned().flatten();
        // Everything heard so far, even when this piece gets no context.
        let said = Some(c.texts.iter().flatten().cloned().collect::<Vec<_>>().join(" ")).filter(|s| !s.trim().is_empty());
        let hinted = heard.verdict.hinted();
        let cfg = if hinted {
            pipeline::with_words(&cfg, &c.words)
        } else {
            // Not clearly talking: nothing for the model to read back.
            diag::log(&format!("piece sent bare (no hints, no context), {:?}: {}", heard.verdict, heard.ears.describe()));
            before = None;
            pipeline::without_hints(&cfg)
        };
        // Not clearly talking and nothing said yet: whatever comes back is
        // judged by the alphabet of this person's last dictations.
        let said = if hinted { said } else { said.or_else(|| c.usual.clone()) };
        let index = c.texts.len();
        c.texts.push(None);
        pipeline::piece_sent(&cfg);
        let store = chunks.clone();
        let tongue = c.tongue.clone();
        let Listened { ears, verdict, wav } = heard;
        let handle = tauri::async_runtime::spawn(async move {
            let ask = ask_for(ears, verdict, before.as_deref(), said.as_deref(), &tongue);
            let r = pipeline::transcribe_after(wav, &cfg, &ask).await;
            if let Ok(t) = &r {
                store.lock().completed(index, t.clone());
            }
            r
        });
        c.cut += at;
        c.pieces.push(handle);
    });
}

/// Transcribes what's left after the last piece, then stitches all pieces in
/// order. Falls back to `None` (send the whole recording) if any piece failed.
pub(super) async fn stitch(chunks: Arc<Mutex<Chunks>>, captured: &audio::Captured, cfg: &NativeConfig) -> Option<String> {
    let (cut, pieces, floor, before, said, usual, tongue) = {
        let mut c = chunks.lock();
        let said = c.texts.iter().flatten().cloned().collect::<Vec<_>>().join(" ");
        (c.cut, std::mem::take(&mut c.pieces), c.floor, c.texts.last().cloned().flatten(), said, c.usual.clone(), c.tongue.clone())
    };
    if pieces.is_empty() {
        return None;
    }
    let tail = captured.raw.get(cut..).unwrap_or_default();
    let mut tail_task = None;
    if dsp::tail_worth_sending(tail, captured.rate, floor) {
        // The end of a dictation is where speech models make words up on
        // silence: as for the pieces, only talking goes out.
        let mut heard = listen_apart(tail, captured.rate, floor, audio::to_wav(tail, captured.rate)).await;
        heard.verdict = heard.ears.in_passing();
        if !heard.verdict.sent() {
            diag::log(&format!("last piece not sent, nobody talking in it: {}", heard.ears.describe()));
        } else {
            chunks.lock().heard_ms += heard.ears.detector_ms.unwrap_or(heard.ears.loud_ms);
            let hinted = heard.verdict.hinted();
            let (cfg, before) = if hinted {
                (cfg.clone(), before)
            } else {
                diag::log(&format!("last piece sent bare (no hints, no context), {:?}: {}", heard.verdict, heard.ears.describe()));
                (pipeline::without_hints(cfg), None)
            };
            let said = Some(said).filter(|s| !s.trim().is_empty());
            // As for the pieces: not clearly talking and nothing said yet,
            // judged by the last dictations.
            let said = if hinted { said } else { said.or(usual) };
            let Listened { ears, verdict, wav } = heard;
            tail_task = Some(tauri::async_runtime::spawn(async move {
                let ask = ask_for(ears, verdict, before.as_deref(), said.as_deref(), &tongue);
                pipeline::transcribe_after(wav, &cfg, &ask).await
            }));
        }
    }
    finish_stitch(chunks, pieces, tail_task, cfg).await
}

type Piece = tauri::async_runtime::JoinHandle<std::result::Result<String, pipeline::PipelineError>>;

/// Waits for every piece (and the last one, if sent) and joins them.
async fn finish_stitch(chunks: Arc<Mutex<Chunks>>, pieces: Vec<Piece>, tail_task: Option<Piece>, cfg: &NativeConfig) -> Option<String> {
    let had_tail = tail_task.is_some();
    let mut parts = Vec::new();
    let mut pending = pieces.into_iter().chain(tail_task);
    while let Some(p) = pending.next() {
        match p.await {
            Ok(Ok(t)) => parts.push(t),
            _ => {
                // Dropping a JoinHandle would detach the provider task. It
                // could still type while the whole recording is retried.
                chunks.lock().close(true);
                for task in pending {
                    task.abort();
                }
                // The shortcut for a previous piece may already be on its
                // way to the editor. Wait for its result before retrying.
                join_typer(&chunks).await;
                return None;
            }
        }
    }
    // The language the dictation settled on, when Settings name none.
    let tongue = chunks.lock().tongue.clone();
    let language = pipeline::language_of(cfg, Some(&tongue));
    // The last piece may have started before the others were back: judge its
    // alphabet again against all of them (it isn't typed live, so this is safe).
    if had_tail && parts.len() > 1 {
        let earlier = parts[..parts.len() - 1].join(" ");
        let last = parts.len() - 1;
        let kept = textflow::drop_stray_script(&parts[last], &language, Some(&earlier));
        if kept != parts[last].trim() {
            diag::log("took a line in another alphabet off the end of the dictation");
            parts[last] = kept;
        }
    }
    chunks.lock().parts = parts.clone();
    // The first piece had nothing before it to be judged against: a breath
    // heard as Japanese "はい" came through. Judge it now against the rest.
    // Only the final text changes (it replaces what live typing typed, where
    // that's safe); `parts` keeps what was typed, for the words never typed.
    if parts.len() > 1 {
        let rest = parts[1..].join(" ");
        let kept = textflow::drop_stray_script(&parts[0], &language, Some(&rest));
        if kept != parts[0].trim() {
            diag::log("took a word in another alphabet off the start of the dictation");
            parts[0] = kept;
        }
    }
    Some(textflow::join_parts(&parts))
}

async fn join_typer(chunks: &Arc<Mutex<Chunks>>) {
    let handle = {
        let mut c = chunks.lock();
        c.typer = None;
        c.typing.take()
    };
    if let Some(handle) = handle {
        let _ = tauri::async_runtime::spawn_blocking(move || handle.join()).await;
    }
}

/// Waits for any shortcut already in flight and returns only the pieces sent.
pub(super) async fn finish_typing(chunks: &Arc<Mutex<Chunks>>) -> (String, usize) {
    join_typer(chunks).await;
    let c = chunks.lock();
    (c.typed.clone(), c.typed_pieces)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn a_late_reply_cannot_type_or_preview_after_cancel_and_restart() {
        let old = Arc::new(Mutex::new(Chunks { texts: vec![None], ..Default::default() }));
        let (show, previews) = mpsc::channel();
        let (release, delayed) = mpsc::channel();
        let provider = {
            let old = old.clone();
            let show = show.clone();
            std::thread::spawn(move || {
                delayed.recv().unwrap();
                let mut old = old.lock();
                old.publish_preview(0, "Old preview".into(), |text| show.send(text).unwrap());
                old.completed(0, "Old words".into());
            })
        };
        old.lock().close(true);
        let mut next = Chunks { texts: vec![None], ..Default::default() };
        next.publish_preview(0, "New preview".into(), |text| show.send(text).unwrap());
        next.completed(0, "New words".into());
        release.send(()).unwrap();
        provider.join().unwrap();
        assert_eq!(previews.try_iter().collect::<Vec<_>>(), ["New preview"]);
        assert_eq!(old.lock().next_type, 0);
        assert_eq!(old.lock().texts, [None]);
        assert_eq!(next.next_type, 1);
    }

    #[test]
    fn stop_keeps_ordered_pieces_without_sending_late_drafts() {
        let mut c = Chunks { cut: 100, texts: vec![None, None], ..Default::default() };
        c.publish_preview(0, "Old cut".into(), |_| panic!("repeated an older tail"));
        let (tx, rx) = mpsc::channel();
        c.typer = Some(tx);
        c.close(false);
        c.publish_preview(100, "Too late".into(), |_| panic!("preview after key-up"));
        c.completed(1, "second".into());
        assert_eq!(c.next_type, 0);
        c.completed(0, "first".into());
        assert_eq!(c.texts, [Some("first".into()), Some("second".into())]);
        assert_eq!(c.next_type, 0);
        assert!(rx.try_recv().is_err());
        assert!(c.closed && !c.cancelled);
    }

    #[test]
    fn a_failed_piece_aborts_the_remaining_requests_before_retry() {
        let chunks = Arc::new(Mutex::new(Chunks::default()));
        let (tx, rx) = mpsc::channel();
        chunks.lock().typer = Some(tx);
        let progress = chunks.clone();
        chunks.lock().typing = Some(std::thread::spawn(move || {
            // Simulate a paste that returns only after the queue closes.
            assert_eq!(rx.recv_timeout(Duration::from_secs(2)), Err(mpsc::RecvTimeoutError::Disconnected));
            let mut c = progress.lock();
            c.typed = "already sent".into();
            c.typed_pieces = 1;
        }));
        let failed = tauri::async_runtime::spawn(async { Err(pipeline::PipelineError::no_speech()) });
        let (dropped, notice) = mpsc::channel::<()>();
        let tail = tauri::async_runtime::spawn(async move {
            let _until_cancel = dropped;
            std::future::pending().await
        });
        let result = tauri::async_runtime::block_on(finish_stitch(chunks.clone(), vec![failed], Some(tail), &NativeConfig::default()));
        assert!(result.is_none());
        assert!(chunks.lock().cancelled);
        assert!(chunks.lock().typing.is_none());
        assert_eq!(chunks.lock().typed, "already sent");
        assert_eq!(tauri::async_runtime::block_on(finish_typing(&chunks)), ("already sent".into(), 1));
        assert_eq!(notice.recv_timeout(Duration::from_secs(2)), Err(mpsc::RecvTimeoutError::Disconnected));
    }
}
