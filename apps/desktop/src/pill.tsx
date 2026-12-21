import { useEffect, useRef, useState, type MouseEvent } from 'react';
import { createRoot } from 'react-dom/client';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { getCurrentWindow } from '@tauri-apps/api/window';
import '@fontsource-variable/inter';
import { Bird } from './brand';
import './pill.css';

type Mode = 'hidden' | 'recording' | 'processing' | 'done' | 'error' | 'hint' | 'cancelled' | 'learn';

interface PillState {
  mode: Mode;
  message: string | null;
  sound: boolean;
}

const LABELS: Record<Mode, string> = {
  hidden: 'CommaBird',
  recording: 'Listening',
  processing: 'Processing',
  done: 'Dictation complete',
  error: 'Dictation error',
  hint: 'Dictation tip',
  cancelled: 'Dictation cancelled',
  learn: 'Save a word',
};
const BARS = 15;
const inTauri = '__TAURI_INTERNALS__' in window;
/** Windows moves the pill itself while it's dragged (spot_drag_start). */
const onWindows = /Windows/.test(navigator.userAgent);

// ---- sounds: two soft sine notes, rising to start and falling to stop -------

let ctx: AudioContext | null = null;
function chime(notes: number[]) {
  try {
    ctx ??= new AudioContext();
    const now = ctx.currentTime;
    notes.forEach((freq, i) => {
      const t = now + i * 0.075;
      const osc = ctx!.createOscillator();
      const gain = ctx!.createGain();
      osc.type = 'sine';
      osc.frequency.value = freq;
      gain.gain.setValueAtTime(0, t);
      gain.gain.linearRampToValueAtTime(0.07, t + 0.012);
      gain.gain.exponentialRampToValueAtTime(0.0001, t + 0.16);
      osc.connect(gain).connect(ctx!.destination);
      osc.start(t);
      osc.stop(t + 0.18);
    });
  } catch {
    /* sound is a nicety */
  }
}

function Pill() {
  // ?mode=recording previews the pill in a plain browser.
  const preview = new URLSearchParams(location.search);
  const [state, setState] = useState<PillState>({
    mode: (preview.get('mode') as Mode) ?? 'hidden',
    message: preview.get('message'),
    sound: false,
  });
  const [elapsed, setElapsed] = useState(0);
  const [partial, setPartial] = useState(preview.get('partial') ?? '');
  const level = useRef(0);
  const bars = useRef<(HTMLSpanElement | null)[]>([]);
  const startedAt = useRef(0);
  const prevMode = useRef<Mode>('hidden');
  const pillEl = useRef<HTMLDivElement>(null);
  const captionEl = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!inTauri) return;
    const a = listen<PillState>('pill:state', (e) => setState(e.payload));
    const b = listen<number>('pill:level', (e) => {
      level.current = e.payload;
    });
    const c = listen<string>('pill:partial', (e) => setPartial(e.payload));
    return () => {
      a.then((f) => f());
      b.then((f) => f());
      c.then((f) => f());
    };
  }, []);

  useEffect(() => {
    if (inTauri || state.mode !== 'recording') return;
    const id = window.setInterval(() => (level.current = 0.35 + Math.random() * 0.5), 120);
    return () => window.clearInterval(id);
  }, [state.mode]);

  // Sounds and the timer react to mode changes.
  useEffect(() => {
    const prev = prevMode.current;
    prevMode.current = state.mode;
    if (state.mode !== 'recording') setPartial('');
    if (state.mode === 'recording' && prev !== 'recording') {
      startedAt.current = performance.now();
      setElapsed(0);
      level.current = 0;
      if (state.sound) chime([587, 880]);
    }
    if (state.mode === 'processing' && prev === 'recording' && state.sound) chime([784, 523]);
  }, [state]);

  // Animate the meter outside React for a smooth 60 fps.
  useEffect(() => {
    if (state.mode !== 'recording') return;
    let raf = 0;
    const reduced = window.matchMedia('(prefers-reduced-motion: reduce)');
    let lastMeter = -Infinity;
    const heights = new Array(BARS).fill(0.1);
    let shown = 0;
    let lastSec = -1;
    const tick = (now: number) => {
      // Keep the timer and actual input feedback in reduced motion, but
      // light fixed segments instead of oscillating the waveform.
      const still = reduced.matches;
      if (still && now - lastMeter < 160) {
        raf = requestAnimationFrame(tick);
        return;
      }
      lastMeter = now;
      shown += (level.current - shown) * 0.3;
      const t = now / 1000;
      for (let i = 0; i < BARS; i++) {
        const el = bars.current[i];
        if (!el) continue;
        if (still) {
          el.style.transform = 'scaleY(0.55)';
          el.style.opacity = i < level.current * BARS ? '1' : '0.3';
          continue;
        }
        el.style.opacity = '';
        const centre = 1 - (Math.abs(i - (BARS - 1) / 2) / ((BARS - 1) / 2)) * 0.6;
        const idle = 0.1 + 0.05 * Math.sin(t * 4.5 + i * 0.8);
        const target = Math.max(idle, shown * centre * (0.8 + 0.2 * Math.sin(t * 9 + i * 1.9)));
        heights[i] += (target - heights[i]) * 0.35;
        el.style.transform = `scaleY(${Math.min(1, Math.max(0.12, heights[i] * 1.5))})`;
      }
      const sec = Math.floor((now - startedAt.current) / 1000);
      if (sec !== lastSec) {
        lastSec = sec;
        setElapsed(sec);
      }
      raf = requestAnimationFrame(tick);
    };
    raf = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(raf);
  }, [state.mode]);

  const { mode, message } = state;
  const visible = mode !== 'hidden';

  // Tell the app where the pill is, so only the pill itself (not the clear
  // window around it) catches the mouse. It moves as its width and the words
  // above it change.
  useEffect(() => {
    const el = pillEl.current;
    if (!inTauri || !el) return;
    const report = () => {
      const r = el.getBoundingClientRect();
      const box = visible ? { x: r.left, y: r.top, width: r.width, height: r.height } : { x: 0, y: 0, width: 0, height: 0 };
      invoke('pill_hitbox', box).catch(() => {});
    };
    const ro = new ResizeObserver(report);
    ro.observe(el);
    if (captionEl.current) ro.observe(captionEl.current);
    el.addEventListener('transitionend', report);
    report();
    return () => {
      ro.disconnect();
      el.removeEventListener('transitionend', report);
    };
  }, [visible]);

  // Drag the pill anywhere; a double-click puts it back. (A Mac drag eats the
  // mouse-up, so the second press of a double-click is read from its count.)
  // On Windows the app moves it itself.
  const onMouseDown = (e: MouseEvent) => {
    if (!inTauri || e.button !== 0) return;
    if (e.detail >= 2) {
      invoke('spot_reset').catch(() => {});
      return;
    }
    if (!onWindows) getCurrentWindow().startDragging().catch(() => {});
    invoke('spot_drag_start').catch(() => {});
  };
  // A right-click puts it back too.
  const onContextMenu = (e: MouseEvent) => {
    e.preventDefault();
    if (inTauri) invoke('spot_reset').catch(() => {});
  };
  const answer = (add: boolean) => {
    if (inTauri) invoke('learn_answer', { word: message, add }).catch(() => {});
    else setState({ mode: add ? 'done' : 'cancelled', message: null, sound: false });
  };
  const command = mode === 'recording' && message === 'command';
  // While processing, a note on why it's taking longer (a provider's limits).
  const caption = mode === 'recording' ? tail(partial, 110) : mode === 'processing' && message ? message : '';
  const mm = Math.floor(elapsed / 60);
  const ss = String(elapsed % 60).padStart(2, '0');

  return (
    <div className="stage" aria-hidden={!visible}>
      <div ref={captionEl} className={`caption ${caption ? 'in' : 'out'}`}>{caption || '\u00a0'}</div>
      <div
        role="group"
        aria-label={command ? 'Voice command' : LABELS[mode]}
        ref={pillEl}
        className={`pill mode-${mode} ${command ? 'command' : ''} ${visible ? 'in' : 'out'}`}
        onMouseDown={onMouseDown}
        onContextMenu={onContextMenu}
      >
        <Bird size={32} />
        {mode === 'recording' && (
          <div className="row">
            {command && <span className="tag">Command</span>}
            <div className="wave" aria-hidden="true">
              {Array.from({ length: BARS }, (_, i) => (
                <span key={i} ref={(el) => { bars.current[i] = el; }} />
              ))}
            </div>
            <span className="time">
              <span className="record-dot" />{mm}:{ss}
            </span>
          </div>
        )}
        {mode === 'processing' && (
          <div className="row center">
            Processing
            <div className="dots" aria-hidden="true">
              <span />
              <span />
              <span />
            </div>
          </div>
        )}
        {mode === 'done' && (
          <svg aria-hidden="true" className="check" viewBox="0 0 24 24" width="22" height="22">
            <path d="M5 12.5l4.5 4.5L19 7.5" />
          </svg>
        )}
        {(mode === 'error' || mode === 'hint') && (
          <div className="row msg">
            {mode === 'error' && <span className="bad" aria-hidden="true">!</span>}
            <span className="text">{message}</span>
          </div>
        )}
        {mode === 'cancelled' && <div className="row msg"><span className="text dim">Cancelled</span></div>}
        {mode === 'learn' && message && (
          <div className="row msg">
            <span className="text">
              Add <b>{message}</b> to your words?
            </span>
            <button
              className="pill-btn add"
              onMouseDown={(e) => e.stopPropagation()}
              onClick={() => answer(true)}
            >
              Add
            </button>
            <button
              className="pill-btn no"
              aria-label="No thanks"
              onMouseDown={(e) => e.stopPropagation()}
              onClick={() => answer(false)}
            >
              <svg aria-hidden="true" viewBox="0 0 20 20" width="12" height="12">
                <path d="M5 5l10 10M15 5L5 15" />
              </svg>
            </button>
          </div>
        )}
      </div>
    </div>
  );
}

/** The last few words of what you've said, cut at a word boundary. */
function tail(text: string, max: number): string {
  const t = text.trim().replace(/\s+/g, ' ');
  if (t.length <= max) return t;
  const cut = t.slice(t.length - max);
  const space = cut.indexOf(' ');
  return '…' + (space > 0 && space < 24 ? cut.slice(space + 1) : cut);
}

createRoot(document.getElementById('pill-root')!).render(<Pill />);
