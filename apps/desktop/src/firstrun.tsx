// The last two first-run steps: picking a hotkey that won't fight other
// apps, and a short practice where the user holds it, talks and lets go, with
// every stage lighting up as it really happens.

import { useEffect, useRef, useState, type ReactNode } from 'react';
import { Bird, Voiceprint } from './brand';
import { inTauri, isMac, singleKeyName } from './api';
import { AccessibilityBanner, HotkeyInput, Icon, Keys } from './components';
import { useStore } from './store';

export function HotkeyStep({ back, next }: { back: () => void; next: () => void }) {
  const { hotkeyError } = useStore();
  return (
    <>
      <h1>Your hotkey</h1>
      <p className="lead">
        Use a different shortcut from your installed copy. Hold it to talk or tap once to start and again to finish.
      </p>
      <AccessibilityBanner />
      <div className="card pad">
        <HotkeyInput presets />
      </div>
      <div className="foot">
        <button className="btn ghost" onClick={back}>
          Back
        </button>
        <button className="btn primary big" disabled={!!hotkeyError} onClick={next}>
          Continue <Icon name="arrow" />
        </button>
      </div>
    </>
  );
}

/** Where the practice dictation is. */
type Try = 'ready' | 'listening' | 'tapped' | 'writing' | 'done' | 'empty' | 'cancelled' | 'error';

/** Holding shorter than this counts as a tap (keylogic.rs uses the same). */
const TAP_MS = 380;

/** True when this key event is the hotkey (the last key of a combo). */
function isHotkey(e: KeyboardEvent, hotkey: string): boolean {
  return hotkey.includes('+') ? hotkey.split('+').pop() === e.code : singleKeyName(e.code) === hotkey;
}

export function PracticeStep({ back, finish, onState }: { back: () => void; finish: () => void; onState: (t: Try, said: string) => void }) {
  const { prefs, phase, phaseMessage, history } = useStore();
  const [text, setText] = useState('');
  const [state, setState] = useState<Try>('ready');
  const [focused, setFocused] = useState(true);
  const [stuck, setStuck] = useState(false);
  const box = useRef<HTMLTextAreaElement>(null);
  const latest = useRef({ phase, history, text });
  latest.current = { phase, history, text };
  const before = useRef({ history: history.length, text: '' });
  const prevPhase = useRef(phase);
  const downAt = useRef(0);
  const [won, setWon] = useState(false);
  // A Mac's Caps Lock toggles in hardware, so it can only be tapped.
  const tapOnly = isMac && prefs.hotkey === 'CapsLock';

  // Follow the real dictation.
  useEffect(() => {
    const prev = prevPhase.current;
    prevPhase.current = phase;
    if (phase === prev) return;
    if (phase === 'recording') {
      before.current = { history: latest.current.history.length, text: latest.current.text };
      setState(tapOnly ? 'tapped' : 'listening');
      setStuck(false);
    } else if (phase === 'processing') setState('writing');
    else if (phase === 'error') setState('error');
    else if (phase === 'idle' && prev === 'recording') setState('cancelled');
    else if (phase === 'idle' && prev === 'processing') {
      // The words and the history entry land around the same moment as "idle".
      const t = window.setTimeout(() => {
        const l = latest.current;
        const typed = l.text.trim() !== before.current.text.trim();
        const added = l.history.length > before.current.history && !l.history[0]?.error;
        setState(typed || added ? 'done' : 'empty');
      }, 700);
      return () => window.clearTimeout(t);
    }
  }, [phase]);

  useEffect(() => {
    if (state === 'done') setWon(true);
    const said = state === 'done' ? (latest.current.history[0]?.text ?? latest.current.text) : '';
    onState(state, said);
  }, [state]);

  // Notice a tap (press and release while CommaBird keeps listening), to say why it's still listening.
  useEffect(() => {
    if (tapOnly) return;
    const down = (e: KeyboardEvent) => {
      if (!e.repeat && isHotkey(e, prefs.hotkey)) downAt.current = Date.now();
    };
    const up = (e: KeyboardEvent) => {
      if (!isHotkey(e, prefs.hotkey) || !downAt.current) return;
      const short = Date.now() - downAt.current < TAP_MS;
      downAt.current = 0;
      if (short)
        window.setTimeout(() => {
          if (latest.current.phase === 'recording') setState('tapped');
        }, 120);
    };
    window.addEventListener('keydown', down, true);
    window.addEventListener('keyup', up, true);
    return () => {
      window.removeEventListener('keydown', down, true);
      window.removeEventListener('keyup', up, true);
    };
  }, [prefs.hotkey, tapOnly]);

  // Nothing after a while: point at the usual reasons.
  useEffect(() => {
    if (state !== 'ready') return;
    const t = window.setTimeout(() => setStuck(true), 14000);
    return () => window.clearTimeout(t);
  }, [state]);

  const key = <Keys accel={prefs.hotkey} />;
  const hold = tapOnly ? 'Tap' : 'Hold';
  const letGo = tapOnly || state === 'tapped' ? 'Tap it again' : 'Let go';

  // Each stage: todo, now or done.
  const stage = (i: number): 'todo' | 'now' | 'done' => {
    const at = { ready: 0, empty: 0, cancelled: 0, error: 0, listening: 1, tapped: 1, writing: 2, done: 3 }[state];
    return i < at ? 'done' : i === at ? 'now' : 'todo';
  };

  type Status = { text: ReactNode; tone?: 'live' | 'busy' | 'bad' } | null;
  const STATUS: Record<Try, Status> = {
    ready: null,
    listening: { text: 'Listening… say a sentence, then let go.', tone: 'live' },
    tapped: { text: <>{tapOnly ? 'Listening… ' : 'You tapped, so CommaBird keeps listening hands-free. '}Tap {key} again when you’re done.</>, tone: 'live' },
    writing: { text: 'Writing it down…', tone: 'busy' },
    done: null,
    empty: {
      text: tapOnly ? 'Didn’t hear anything. Tap, talk, then tap again.' : 'Didn’t hear anything. Keep holding the key the whole time you talk.',
      tone: 'bad',
    },
    cancelled: { text: 'Cancelled, so nothing was typed. Try again whenever you’re ready.', tone: 'bad' },
    error: { text: phaseMessage ?? 'Something went wrong. Try again.', tone: 'bad' },
  };
  // Words go wherever the cursor is, so between tries the box has to have it.
  const waiting = state === 'ready' || state === 'empty' || state === 'cancelled';
  const status: Status = waiting && !focused ? { text: 'Click in the box first, so CommaBird knows where to type.' } : STATUS[state];

  return (
    <>
      <h1>
        {tapOnly ? 'Tap' : 'Hold'} to <em>talk</em>
      </h1>
      <p className="lead">{inTauri ? 'Try a fictional sentence here before switching to another app.' : 'Use the shortcut in this box to insert a sample. You don’t need to speak.'}</p>
      <AccessibilityBanner />

      {won ? (
        <div className="lesson-done">
          <div className="lesson-done-head">
            <span className="lesson-done-mark">
              <Icon name="check" />
            </span>
            <div>
              <div className="lesson-done-title">That’s all there is to it.</div>
              <div className="lesson-done-sub">Two more things, for when you need them:</div>
            </div>
          </div>
          <div className="tip">
            <span className="tip-icon">
              <Icon name="hand" size={16} />
            </span>
            <span>
              {tapOnly ? (
                <>Tap to start and tap again to finish, so long thoughts are hands-free.</>
              ) : (
                <>
                  <b>Tap</b> {key} instead of holding to talk hands-free, then tap again to finish.
                </>
              )}
            </span>
          </div>
          <div className="tip">
            <span className="tip-icon">
              <span className="kbd">Esc</span>
            </span>
            <span>Cancels while you talk. Nothing gets typed.</span>
          </div>
        </div>
      ) : (
        <ol className="lesson" aria-live="polite">
          <li className={stage(0)}>
            <span className="lesson-dot">{stage(0) === 'done' ? <Icon name="check" size={13} /> : 1}</span>
            <span className="lesson-label">
              {hold} {key}
            </span>
          </li>
          <li className={stage(1)}>
            <span className="lesson-dot">{stage(1) === 'done' ? <Icon name="check" size={13} /> : 2}</span>
            <span className="lesson-label">
              Say something, like <span className="say">“Hello from CommaBird”</span>
            </span>
          </li>
          <li className={stage(2)}>
            <span className="lesson-dot">{stage(2) === 'done' ? <Icon name="check" size={13} /> : 3}</span>
            <span className="lesson-label">
              {letGo}, and your words appear below
            </span>
          </li>
        </ol>
      )}

      <div className={`lesson-status ${status?.tone ?? ''} ${status ? 'show' : ''}`} key={state}>
        {(status?.tone === 'live' || status?.tone === 'busy') && <span className="live-dot" />}
        {status?.text}
      </div>

      <textarea
        ref={box}
        className={`try practice ${state === 'listening' || state === 'tapped' ? 'listening' : ''}`}
        autoFocus
        aria-label="Practice dictation"
        placeholder="Your words will land here."
        value={text}
        onChange={(e) => setText(e.target.value)}
        onFocus={() => setFocused(true)}
        onBlur={() => setFocused(false)}
      />
      {stuck && (
        <p className="lesson-help">
          Nothing happening? {isMac ? 'Check that CommaBird is allowed under Accessibility, or ' : ''}
          <button className="link" onClick={back}>
            {isMac ? 'pick' : 'Pick'} a different hotkey
          </button>{' '}
          in case another app has this one.
        </p>
      )}

      <div className="foot">
        <button className="btn ghost" onClick={back}>
          Back
        </button>
        <button className="btn primary big" onClick={finish}>
          {won ? 'Start using CommaBird' : 'Skip for now'} <Icon name="arrow" />
        </button>
      </div>
    </>
  );
}

/**
 * Show the key press once before the first try, then follow the real phase.
 */
export function KeyStage({ hotkey, demo, said }: { hotkey: string; demo: boolean; said: string }) {
  const { phase } = useStore();
  const live = phase === 'recording';
  const writing = phase === 'processing';
  const mode = live ? 'live' : writing ? 'writing' : said ? 'said' : demo ? 'demo' : 'rest';
  return (
    <div className={`key-stage ${mode}`}>
      <div className="stage-key">
        <Keys accel={hotkey} large />
      </div>
      <div className="stage-pill example-pill" aria-hidden="true">
        <Bird size={32} />
        {writing ? <>Processing…</> : <><Voiceprint /><span className="record-dot" /></>}
      </div>
      <div className="stage-words">{said || 'Hello from CommaBird.'}</div>
    </div>
  );
}
