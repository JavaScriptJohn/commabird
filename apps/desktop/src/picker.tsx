import { useEffect, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { listen } from '@tauri-apps/api/event';
import { invoke } from '@tauri-apps/api/core';
import '@fontsource-variable/inter';
import { Bird } from './brand';
import './picker.css';

/** The window under the mouse while picking, or null between windows. */
interface Hover {
  name: string;
  icon: string | null;
  already: boolean;
}

/**
 * "Pick a window": a glowing frame laid over the window under the mouse,
 * naming its app. The window itself moves from window to window (Rust
 * places it), so this page only draws the frame and the label.
 */
function Picker() {
  // ?name=Slack&already previews it in a plain browser.
  const preview = new URLSearchParams(location.search);
  const [hover, setHover] = useState<Hover | null>(
    preview.get('name') ? { name: preview.get('name')!, icon: null, already: preview.has('already') } : null,
  );
  useEffect(() => {
    if (!('__TAURI_INTERNALS__' in window)) return;
    const off = listen<Hover | null>('picker:hover', (e) => setHover(e.payload));
    // The frame sits over the window, so its click is the pick.
    const up = (e: PointerEvent) => {
      if (e.button === 0) invoke('pick_window_click').catch(() => {});
    };
    const key = (e: KeyboardEvent) => {
      if (e.key === 'Escape') invoke('pick_window_cancel').catch(() => {});
    };
    window.addEventListener('pointerup', up);
    window.addEventListener('keydown', key);
    return () => {
      off.then((f) => f());
      window.removeEventListener('pointerup', up);
      window.removeEventListener('keydown', key);
    };
  }, []);

  if (!hover) return null;
  return (
    <div className={`frame ${hover.already ? 'already' : ''}`}>
      <div className="corner tl" />
      <div className="corner tr" />
      <div className="corner bl" />
      <div className="corner br" />
      {/* Keyed by app, so the label pops in again for each new app. */}
      <div className="label" key={hover.name}>
        <Bird size={38} />
        {hover.icon ? <img className="icon" src={hover.icon} alt="" /> : null}
        <div className="words">
          <div className="name">{hover.already ? `${hover.name} is already ignored` : `Ignore ${hover.name}`}</div>
          <div className="hint">{hover.already ? 'Pick another window' : 'Click to pick · Esc to cancel'}</div>
        </div>
      </div>
    </div>
  );
}

createRoot(document.getElementById('picker-root')!).render(<Picker />);
