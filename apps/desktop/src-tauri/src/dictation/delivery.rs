//! From a transcript to the field where the hotkey was pressed.

use super::{Phase, Session, Shared};
use crate::{cliptx::Receipt, context, destination::Destination, diag, edits, learn, paste, pill, textflow, APP, LEARN_OFFER};
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Manager};

/// Learns from your fixes: reads the text box again a little after a
/// dictation and, when a word CommaBird typed was respelled by hand, offers to
/// add that spelling to the user's words. Stops as soon as the user moves on
/// (another app, another dictation).
pub(super) fn watch_for_fixes(
    app: &AppHandle, core: &Shared, typed: String, target: Destination, receipt: Arc<Receipt>, entry_id: String,
) {
    if typed.split_whitespace().count() < 2 || !target.has_field() {
        return;
    }
    let (app, core) = (app.clone(), core.clone());
    std::thread::spawn(move || {
        for wait in [6, 10] {
            std::thread::sleep(Duration::from_secs(wait));
            let still = matches!(*core.phase.lock(), Phase::Idle) && core.history.lock().first().is_some_and(|e| e.id == entry_id);
            let enabled = {
                let prefs = &core.stored.lock().prefs;
                prefs.screen_context && prefs.learn_fixes
            };
            if !still || !enabled || !receipt.allows_undo() {
                return;
            }
            let Some(field) = target.before_edit(typed.encode_utf16().count() + 600) else { return };
            let known = core.stored.lock().config.dictionary.clone();
            if let Some((from, to)) = learn::fixes(&typed, &field, &known).into_iter().next() {
                if !matches!(*core.phase.lock(), Phase::Idle) || !core.history.lock().first().is_some_and(|e| e.id == entry_id) {
                    return;
                }
                // No words in the log: only their sizes.
                diag::log(&format!("learn: offering a spelling ({} typed words fixed into {} letters)", from.split(' ').count(), to.chars().count()));
                *LEARN_OFFER.lock() = Some(to.clone());
                pill::show(&app, "learn", Some(to), false);
                pill::hide_after(&app, Duration::from_secs(12));
                return;
            }
        }
    });
}

/// A deferred read timed out. The callback can recover only its own
/// completed transcript, never a newer or unrelated History entry.
pub(crate) fn paste_missed(receipt: &Receipt) -> bool {
    edits::missed(receipt);
    let Some(id) = receipt.entry_id.get() else { return false };
    let Some(app) = APP.get() else { return false };
    let core = app.state::<Shared>();
    if !matches!(*core.phase.lock(), Phase::Idle) {
        return false;
    }
    let newest = core.history.lock().first().cloned();
    let fresh = newest.filter(|e| e.id == *id && e.error.is_none() && !e.text.is_empty());
    let Some(entry) = fresh else { return false };
    if paste::copy(&entry.text).is_err() {
        return false;
    }
    let keys = if cfg!(target_os = "macos") { "⌘V" } else { "Ctrl+V" };
    pill::show(app, "hint", Some(format!("Paste unconfirmed. Full text copied ({keys}).")), false);
    pill::hide_after(app, Duration::from_millis(3400));
    true
}

/// Reads the text before the cursor again just before typing, to fit the
/// dictation into the sentence there. Only when the start of the recording
/// could read it too (`read_before`): two reads that agree the cursor's
/// place is known, or nothing is changed. Logs where the cursor was judged
/// to be (never the text).
pub(super) fn fit_read(target: &Destination, read_before: bool) -> Option<String> {
    let now = if read_before { target.before_edit(context::FIT_LOOK) } else { None };
    diag::log(&format!(
        "fitting to the sentence: cursor at {}{}",
        context::spot(now.as_deref()).name(),
        if read_before && now.is_none() { format!(" (read at start, not now: left as is; {})", context::last_miss()) } else { String::new() }
    ));
    now
}

/// A field with no reliable caret can't safely replace an unpolished draft.
/// If cleanup is wanted, keep that draft out of the field and insert once at
/// key-up. Respect an explicit style and the user's screen-reading preference.
fn defer_draft(
    cfg: &crate::config::NativeConfig, prefs: &crate::config::Prefs, app: Option<&crate::frontapp::FrontApp>,
    has_field: bool, read_cursor: bool,
) -> bool {
    let read_expected = prefs.screen_context && !app.is_some_and(crate::frontapp::is_own_window);
    if has_field && (!read_expected || read_cursor) {
        return false;
    }
    match app.and_then(|a| super::style_for(prefs, a)) {
        Some(style) => crate::pipeline::styled(cfg, &style).cleanup.enabled,
        None => cfg.cleanup.enabled,
    }
}

pub(super) fn spawn_typer(session: &Arc<Session>) {
    let (prefs, chunks) = (&session.prefs, &session.chunks);
    let (target, receipt) = (session.target.clone(), session.receipt.clone());
    let (tx, rx) = std::sync::mpsc::channel::<(usize, String, bool)>();
    let restore = prefs.restore_clipboard;
    let settings = Arc::downgrade(session);
    let progress = Arc::downgrade(chunks);
    let handle = std::thread::spawn(move || {
        for (upto, piece, first) in rx {
            let active = || progress.upgrade().is_some_and(|c| !c.lock().closed);
            if !active() {
                break;
            }
            let (piece, fit_before) = if first {
                let Some(c) = progress.upgrade() else { break };
                let (read_before, keep, app) = {
                    let c = c.lock();
                    (c.before.is_some(), c.keep.clone(), c.start_app.clone())
                };
                let now = fit_read(&target, read_before);
                let Some(s) = settings.upgrade() else { break };
                if cfg!(any(windows, target_os = "macos"))
                    && defer_draft(&s.cfg, &s.prefs, app.as_ref(), target.has_field(), now.is_some())
                {
                    diag::log("live typing: waiting for polished text because the draft couldn't be verified here");
                    c.lock().live_paused = true;
                    break;
                }
                let fitted = context::fit(&piece, now.as_deref(), &keep);
                (fitted, Some(now))
            } else {
                (piece, None)
            };
            // Holding Alt (or Win) to talk would turn Ctrl+V into
            // another shortcut: then the words wait for the end.
            // A selection can be replaced by the completed transcript. Wait
            // until then instead of replacing it with a partial draft.
            let ready = || target.can_insert(true) && active();
            match paste::paste_within(&piece, restore, paste::Stage::Draft, &receipt, ready) {
                Ok(()) => {
                    if first { edits::forget(); }
                    let Some(c) = progress.upgrade() else { break };
                    let mut c = c.lock();
                    if first { c.fit_before = fit_before; }
                    c.typed.push_str(&piece);
                    c.typed_pieces = upto;
                }
                Err(e) => {
                    diag::log(&format!("live typing paused for this dictation: {e}"));
                    if let Some(c) = progress.upgrade() {
                        c.lock().live_paused = true;
                    }
                    break;
                }
            }
        }
    });
    let mut c = chunks.lock();
    c.typer = Some(tx);
    c.typing = Some(handle);
}

/// Insert a completed transcript or finish a live one. The result is the
/// text actually sent to the editor, which can differ from the polished
/// transcript when we only appended the untyped tail.
pub(super) fn insert(session: &Session, typed: &str, whole: &str, untyped: Option<&str>) -> Result<String, String> {
    use textflow::OnScreen;
    let target = &session.target;
    let require_caret = !typed.is_empty();
    #[cfg(windows)]
    let require_caret = if !require_caret && !whole.is_empty() && !session.command && !session.game_chat {
        use crate::destination::FirstPaste;
        match target.first_paste() {
            FirstPaste::Normal => false,
            FirstPaste::CaretOnly => true,
            FirstPaste::Stop => return Err("The destination changed.".into()),
        }
    } else {
        require_caret
    };
    let ready = || target.can_insert(require_caret);
    let (add, in_app) = if typed.is_empty() {
        (whole.to_owned(), whole.to_owned())
    } else {
        // Don't inspect a stale field while the editor is still waiting to
        // read the draft. That could make us paste the whole passage twice.
        if !session.receipt.ready_for_final() {
            return Err("Couldn't confirm the previous live paste.".into());
        }
        // Let the editor finish updating the caret after that read.
        std::thread::sleep(Duration::from_millis(120));
        if !ready() {
            return Err("The destination changed.".into());
        }
        let replacement = textflow::live_replacement(typed, whole, untyped.unwrap_or_default(), true, session.prefs.trailing_space);
        let look = typed.encode_utf16().count() + 200;
        let classify = |screen: &Option<String>| screen.as_deref().map(|s| textflow::live_text_state(s, typed));
        let mut screen = target.before_edit(look);
        let mut seen = classify(&screen);
        if seen == Some(OnScreen::Missing) {
            // Give a busy editor time to apply the last paste.
            std::thread::sleep(Duration::from_millis(350));
            screen = target.before_edit(look);
            seen = classify(&screen);
        }
        let plan = textflow::end_plan(replacement, seen, whole);
        if plan.kept && untyped.is_none() {
            return Err("Couldn't determine which words were missing after retry.".into());
        }
        if plan.erase > 0 {
            // The field can change while waiting for modifiers. If erasing
            // was interrupted, recover the whole transcript on the clipboard.
            let rendered = screen.as_deref().and_then(|s| textflow::live_suffix(s, typed))
                .ok_or("Couldn't verify the live text.")?;
            #[cfg(windows)]
            if !plan.text.is_empty() {
                edits::replace(target, rendered, plan.erase, &plan.text, session.prefs.restore_clipboard, &session.receipt)?;
                diag::log(&format!("live typing end: {} graphemes, on screen {seen:?}, {}", textflow::backspaces_for(typed), plan.what));
                return Ok(whole.to_owned());
            }
            edits::erase(target, rendered, plan.erase)?;
            std::thread::sleep(Duration::from_millis(40));
        }
        diag::log(&format!("live typing end: {} graphemes, on screen {seen:?}, {}", textflow::backspaces_for(typed), plan.what));
        let in_app = if plan.kept { format!("{typed}{}", plan.text) } else { whole.to_owned() };
        (plan.text, in_app)
    };
    if !add.is_empty() {
        paste::paste_within(&add, session.prefs.restore_clipboard, paste::Stage::Final, &session.receipt, ready)?;
    } else if !ready() {
        return Err("The destination changed.".into());
    }
    Ok(in_app)
}

pub(super) fn fallback(app: &AppHandle, text: &str, receipt: &Receipt) {
    let message = if receipt.clipboard_taken() {
        "Clipboard changed. Find the text in History."
    } else if paste::copy(text).is_ok() {
        "Couldn't paste. The text is on your clipboard."
    } else {
        "Couldn't paste or copy. Find the text in History."
    };
    pill::show(app, "error", Some(message.into()), false);
    pill::hide_after(app, Duration::from_millis(3000));
}

#[cfg(test)]
mod tests {
    use super::defer_draft;
    use crate::{config::{AppStyle, NativeConfig, Prefs}, frontapp::FrontApp};

    #[test]
    fn reserve_one_polished_paste_for_unverifiable_fields() {
        let mut cfg = NativeConfig::default();
        cfg.cleanup.enabled = true;
        cfg.cleanup_allowed = true;
        cfg.style_prompts.insert("verbatim".into(), String::new());
        // The first two cases explicitly enable caret context. The preview
        // defaults to local spoken content only. Exercise both configurations.
        let mut prefs = Prefs { screen_context: true, ..Prefs::default() };
        let codex = FrontApp { id: "codex".into(), ..Default::default() };
        let app = Some(&codex);
        assert!(defer_draft(&cfg, &prefs, app, false, false));
        assert!(defer_draft(&cfg, &prefs, app, true, false));
        assert!(!defer_draft(&cfg, &prefs, app, true, true));
        prefs.screen_context = false;
        assert!(!defer_draft(&cfg, &prefs, app, true, false));
        prefs.app_styles.push(AppStyle { app: codex.id.clone(), style: "verbatim".into(), ..Default::default() });
        assert!(!defer_draft(&cfg, &prefs, app, false, false));
        prefs.per_app_style = false;
        assert!(defer_draft(&cfg, &prefs, app, false, false));
        cfg.cleanup.enabled = false;
        assert!(!defer_draft(&cfg, &prefs, app, false, false));
    }
}
