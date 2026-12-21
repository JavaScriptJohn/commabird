import { useEffect, useState, type MouseEvent } from 'react';
import { createRoot } from 'react-dom/client';
import { listen } from '@tauri-apps/api/event';
import { invoke } from '@tauri-apps/api/core';
import { getCurrentWindow } from '@tauri-apps/api/window';
import '@fontsource-variable/inter';
import { Bird } from './brand';
import './callcard.css';

/** What the card shows (callcard.rs `Card`). */
type Card =
  | { kind: 'offer'; app: string }
  | { kind: 'recording'; app: string; autoStop: boolean }
  | { kind: 'saved'; id: string; title: string; lines: number }
  | { kind: 'problem'; title: string; message: string }
  | { kind: 'hidden' };

const inTauri = '__TAURI_INTERNALS__' in window;

/** ?offer=Discord, ?recording=Discord, ?saved, ?problem preview a card in a plain browser. */
function preview(): Card {
  const q = new URLSearchParams(location.search);
  if (q.has('recording')) return { kind: 'recording', app: q.get('recording') || 'Discord', autoStop: !q.has('manual') };
  if (q.has('saved')) return { kind: 'saved', id: 'x', title: q.get('saved') || 'Launch post and beta date', lines: 142 };
  if (q.has('problem')) return { kind: 'problem', title: 'Couldn’t record the call', message: q.get('problem') || 'Add your Groq key first.' };
  return { kind: 'offer', app: q.get('offer') || 'Discord' };
}

function nativeAction(cmd: string, args?: Record<string, unknown>) {
  if (inTauri) invoke(cmd, args).catch(() => {});
}

/** Windows moves the card itself while it's dragged (spot_drag_start). */
const onWindows = /Windows/.test(navigator.userAgent);

/**
 * Drag the card by anything but its buttons; a double-click (or a right-click) glides it back.
 * (A Mac drag eats the mouse-up, so the second press is read from its count.)
 */
function onMouseDown(e: MouseEvent) {
  if (!inTauri || e.button !== 0 || (e.target as Element).closest('button')) return;
  if (e.detail >= 2) {
    nativeAction('spot_reset');
    return;
  }
  if (!onWindows) getCurrentWindow().startDragging().catch(() => {});
  nativeAction('spot_drag_start');
}

/** A right-click glides it back too. */
function onContextMenu(e: MouseEvent) {
  e.preventDefault();
  nativeAction('spot_reset');
}

/**
 * The small card in the corner: offers to record a call when a call app
 * starts using the mic, confirms the recording, and says when the call was
 * saved. It never takes focus from the call.
 */
function CallCard() {
  const [card, setCard] = useState<Card>(inTauri ? { kind: 'hidden' } : preview());
  // The last card stays drawn while the window slides away.
  const [shown, setShown] = useState<Exclude<Card, { kind: 'hidden' }> | null>(card.kind === 'hidden' ? null : card);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (!inTauri) return;
    const show = (c: Card) => {
      setCard(c);
      setBusy(false);
      if (c.kind !== 'hidden') setShown(c);
    };
    const off = listen<Card>('callcard:show', (e) => show(e.payload));
    // A card sent before this page was listening.
    invoke<Card>('callcard_current')
      .then((c) => c.kind !== 'hidden' && show(c))
      .catch(() => {});
    return () => {
      off.then((f) => f());
    };
  }, []);

  if (!shown) return null;
  const leaving = card.kind === 'hidden';
  const act = (cmd: string, args?: Record<string, unknown>) => {
    if (inTauri) return nativeAction(cmd, args);
    // Keep the browser preview interactive without touching any devices.
    if (cmd === 'callcard_record' && shown.kind === 'offer') {
      const recording = { kind: 'recording', app: shown.app, autoStop: true } as const;
      setShown(recording);
      setCard(recording);
    } else {
      setCard({ kind: 'hidden' });
    }
    setBusy(false);
  };
  const close = (
    <button className="close" aria-label="Dismiss notification" onClick={() => act('callcard_dismiss')}>
      <svg aria-hidden="true" viewBox="0 0 20 20" width="12" height="12" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round">
        <path d="M6 6l8 8M14 6l-8 8" />
      </svg>
    </button>
  );

  let body;
  if (shown.kind === 'offer') {
    body = (
      <div className="words">
        <div className="title">{shown.app} is using your mic</div>
        <div className="sub">Record and transcribe both sides of this call with CommaBird?</div>
        <div className="buttons">
          <button
            className="primary"
            disabled={busy}
            onClick={() => {
              setBusy(true);
              act('callcard_record', { callApp: shown.app });
            }}
          >
            <span className="rec" />
            {busy ? 'Starting…' : 'Record call'}
          </button>
          <button className="ghost" onClick={() => act('callcard_dismiss')}>
            Not now
          </button>
          <button className="quiet" aria-label={`Never ask for ${shown.app}`} title={`Never ask for ${shown.app} (Settings > Calls turns it back on)`} onClick={() => act('callcard_never', { callApp: shown.app })}>
            Never
          </button>
        </div>
      </div>
    );
  } else if (shown.kind === 'recording') {
    body = (
      <div className="words">
        <div className="title">Recording · {shown.app}</div>
        <div className="sub">
          {shown.autoStop ? 'Recording stops when the call ends.' : 'Stop recording in Transcribe.'} Follow the transcript live.
        </div>
        <div className="buttons">
          <button className="ghost" onClick={() => act('callcard_open', { id: null })}>
            Watch it live
          </button>
        </div>
      </div>
    );
  } else if (shown.kind === 'saved') {
    body = (
      <div className="words">
        <div className="title">Call saved</div>
        <div className="sub one">
          {shown.title} · {shown.lines} {shown.lines === 1 ? 'line' : 'lines'}
        </div>
        <div className="buttons">
          <button className="primary" onClick={() => act('callcard_open', { id: shown.id })}>
            Open transcript
          </button>
        </div>
      </div>
    );
  } else {
    body = (
      <div className="words">
        <div className="title">{shown.title}</div>
        <div className="sub">{shown.message}</div>
        <div className="buttons">
          <button className="ghost" onClick={() => act('callcard_open', { id: null })}>
            Open CommaBird
          </button>
        </div>
      </div>
    );
  }
  return (
    <div role="region" aria-label="CommaBird calls" data-kind={shown.kind} aria-hidden={leaving} inert={leaving} className={`card ${leaving ? 'leaving' : ''}`} key={shown.kind} onMouseDown={onMouseDown} onContextMenu={onContextMenu}>
      <div className="card-mark" aria-hidden="true">
        <Bird size={44} />
        {shown.kind === 'recording' && <span className="record-dot" />}
        {shown.kind === 'saved' && <span className="saved"><Check /></span>}
        {shown.kind === 'problem' && <span className="problem">!</span>}
      </div>
      {body}
      {close}
    </div>
  );
}

function Check() {
  return (
    <svg aria-hidden="true" viewBox="0 0 20 20" width="20" height="20" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
      <path d="M5 10.5l3.2 3.2L15 7" />
    </svg>
  );
}

if (/Mac/.test(navigator.userAgent)) document.documentElement.classList.add('mac');
createRoot(document.getElementById('callcard-root')!).render(<CallCard />);
