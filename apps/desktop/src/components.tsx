import { useEffect, useRef, useState, type ReactNode } from 'react';
import { PROVIDERS, type ProviderId } from '@commabird/core';
import { openUrl } from '@tauri-apps/plugin-opener';
import { api, hotkeyParts, inTauri, isMac, onMainShown, onMicLevel, OS, singleKeyName, usLikeKeyboard } from './api';
import { adviseHotkey, BEST, pickWarning, type Advice, type AdviceLevel, type Machine } from './hotkeys';
import { useStore } from './store';

// ---- icons (1.8px strokes, 20px grid) ---------------------------------------

const paths: Record<string, ReactNode> = {
  home: <path d="M3.5 9.5L10 4l6.5 5.5V16a1 1 0 0 1-1 1h-3.5v-4.5h-4V17H4.5a1 1 0 0 1-1-1z" />,
  history: (
    <>
      <circle cx="10" cy="10" r="6.5" />
      <path d="M10 6.5V10l2.5 1.5" />
    </>
  ),
  sparkle: <path d="M10 3.5l1.6 4.2 4.4 1.3-4.4 1.3L10 14.5l-1.6-4.2L4 9l4.4-1.3zM15.5 13.5l.6 1.5 1.4.5-1.4.5-.6 1.5-.6-1.5-1.4-.5 1.4-.5z" />,
  sliders: (
    <>
      <path d="M4 6.5h7M15 6.5h1M4 13.5h1M9 13.5h7" />
      <circle cx="13" cy="6.5" r="2" />
      <circle cx="7" cy="13.5" r="2" />
    </>
  ),
  copy: (
    <>
      <rect x="7" y="7" width="9" height="9" rx="2" />
      <path d="M13 7V5.5a1.5 1.5 0 0 0-1.5-1.5h-6A1.5 1.5 0 0 0 4 5.5v6A1.5 1.5 0 0 0 5.5 13H7" />
    </>
  ),
  pen: <path d="M12.5 4.5l3 3L8 15H5v-3zM11 6l3 3" />,
  plus: <path d="M10 4.5v11M4.5 10h11" />,
  trash: <path d="M4.5 6h11M8 6V4.5h4V6M6 6l.7 9.2a1 1 0 0 0 1 .8h4.6a1 1 0 0 0 1-.8L14 6" />,
  retry: (
    <>
      <path d="M15.5 6.5A6.5 6.5 0 1 0 16.5 11" />
      <path d="M16 3v3.8h-3.8" />
    </>
  ),
  eye: (
    <>
      <path d="M2.5 10s2.8-5 7.5-5 7.5 5 7.5 5-2.8 5-7.5 5-7.5-5-7.5-5z" />
      <circle cx="10" cy="10" r="2.2" />
    </>
  ),
  key: (
    <>
      <circle cx="6.5" cy="13.5" r="3" />
      <path d="M8.6 11.4L15.5 4.5M13 7l2 2M11.5 8.5l1.5 1.5" />
    </>
  ),
  lock: (
    <>
      <rect x="4.5" y="9" width="11" height="8" rx="2" />
      <path d="M7 9V6.8a3 3 0 0 1 6 0V9" />
    </>
  ),
  check: <path d="M5 10.5l3.2 3.2L15 7" />,
  info: (
    <>
      <circle cx="10" cy="10" r="7" />
      <path d="M10 9.2v4.6M10 6.4v.2" />
    </>
  ),
  alert: <path d="M10 3.6l7.2 12.6H2.8zM10 8.6v3.6M10 14.3v.2" />,
  hand: <path d="M7.5 10V4.8a1.3 1.3 0 0 1 2.6 0V9.5M10.1 9.2V3.8a1.3 1.3 0 0 1 2.6 0v5.6M12.7 9.4V5.2a1.3 1.3 0 0 1 2.6 0v6.4c0 3-2 5-5 5h-.6c-1.6 0-2.8-.7-3.7-2L3.8 11a1.3 1.3 0 0 1 2-1.6l1.7 1.8" />,
  text: <path d="M4 5.5h12M4 9h12M4 12.5h7.5" />,
  x: <path d="M6 6l8 8M14 6l-8 8" />,
  search: (
    <>
      <circle cx="9" cy="9" r="4.8" />
      <path d="M12.6 12.6L16 16" />
    </>
  ),
  target: (
    <>
      <circle cx="10" cy="10" r="5.6" />
      <circle cx="10" cy="10" r="1.5" fill="currentColor" stroke="none" />
      <path d="M10 2.2v2.6M10 15.2v2.6M2.2 10h2.6M15.2 10h2.6" />
    </>
  ),
  mic: (
    <>
      <rect x="7.5" y="3" width="5" height="9" rx="2.5" />
      <path d="M5 9.5a5 5 0 0 0 10 0M10 14.5V17" />
    </>
  ),
  external: <path d="M8 5H5.5A1.5 1.5 0 0 0 4 6.5v8A1.5 1.5 0 0 0 5.5 16h8a1.5 1.5 0 0 0 1.5-1.5V12M11 4h5v5M16 4l-7 7" />,
  file: <path d="M11.5 3.5H6a1 1 0 0 0-1 1v11a1 1 0 0 0 1 1h8a1 1 0 0 0 1-1V7zM11.5 3.5V7H15M7.5 10.5h5M7.5 13h3.5" />,
  chart: <path d="M4 16h12M6 13.5V10M10 13.5V5.5M14 13.5V8" />,
  expand: <path d="M5 8l5 5 5-5" />,
  arrow: <path d="M4.5 10h11M11 5.5l4.5 4.5-4.5 4.5" />,
  share: (
    <>
      <circle cx="14.5" cy="5.5" r="2" />
      <circle cx="5.5" cy="10" r="2" />
      <circle cx="14.5" cy="14.5" r="2" />
      <path d="M7.3 9.1l5.4-2.7M7.3 10.9l5.4 2.7" />
    </>
  ),
  play: <path d="M7 4.8v10.4a.8.8 0 0 0 1.2.7l8-5.2a.8.8 0 0 0 0-1.4l-8-5.2A.8.8 0 0 0 7 4.8z" fill="currentColor" stroke="none" />,
  pause: (
    <>
      <rect x="5.5" y="4.5" width="3" height="11" rx="1" fill="currentColor" stroke="none" />
      <rect x="11.5" y="4.5" width="3" height="11" rx="1" fill="currentColor" stroke="none" />
    </>
  ),
  mail: (
    <>
      <rect x="3.5" y="5" width="13" height="10" rx="2" />
      <path d="M4 6l6 4.5L16 6" />
    </>
  ),
};

export function scrollBehavior(): ScrollBehavior {
  return window.matchMedia('(prefers-reduced-motion: reduce)').matches ? 'instant' : 'smooth';
}

export function Icon({ name, size = 18 }: { name: keyof typeof paths | string; size?: number }) {
  return (
    <svg aria-hidden="true" width={size} height={size} viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth={1.7} strokeLinecap="round" strokeLinejoin="round">
      {paths[name]}
    </svg>
  );
}

/** Keep the sidebar and Home in agreement, including failed registrations. */
export function useVoiceState() {
  const { phase, missingKeys, hotkeyError } = useStore();
  if (phase === 'recording') return { cls: 'rec', text: 'Listening' };
  if (phase === 'processing') return { cls: 'busy', text: 'Processing' };
  if (missingKeys.length) return { cls: 'warn', text: 'Key needed' };
  if (hotkeyError) return { cls: 'warn', text: 'Check hotkey' };
  if (phase === 'error') return { cls: 'warn', text: 'Check dictation' };
  return { cls: 'ready', text: 'Ready' };
}

export function Toggle({ on, onChange, label }: { on: boolean; onChange: (v: boolean) => void; label: string }) {
  return <button className={`toggle ${on ? 'on' : ''}`} role="switch" aria-checked={on} aria-label={label} onClick={() => onChange(!on)} />;
}

export function Keys({ accel, dark, large }: { accel: string; dark?: boolean; large?: boolean }) {
  return (
    <span className="kbd-row">
      {hotkeyParts(accel).map((k, i) => {
        const modifier = isMac && (k.startsWith('⌃ ') || k.startsWith('⌥ '));
        return (
          <kbd key={i} className={`kbd ${dark ? 'on-dark' : ''} ${large ? 'lg' : ''}`} title={modifier ? k : undefined}>
            {modifier ? <>{k[0]}<span className="modifier-name">{k.slice(1)}</span></> : k}
          </kbd>
        );
      })}
    </span>
  );
}

export function open(url: string) {
  if (inTauri) openUrl(url).catch(() => {});
}

// ---- hotkey recorder --------------------------------------------------------

const MOD_CODES = new Set(['ControlLeft', 'ControlRight', 'ShiftLeft', 'ShiftRight', 'AltLeft', 'AltRight', 'MetaLeft', 'MetaRight']);

const PRESETS = [
  { accel: BEST, note: 'Default for CommaBird Source' },
  { accel: isMac ? 'RightAlt' : 'CapsLock', note: 'One key' },
  { accel: 'Ctrl+Shift+Space', note: 'Combo' },
];

/** What the hotkey advice needs to know about this computer, asked once and shared. */
let machineCache: { at: number; machine: Promise<Machine> } | null = null;
export function useMachine(): Machine | null {
  const [machine, setMachine] = useState<Machine | null>(null);
  useEffect(() => {
    // Asked again after a minute, in case an app was installed or quit meanwhile.
    if (!machineCache || Date.now() - machineCache.at > 60_000) {
      const asked = Promise.all([api.presentApps().catch(() => [] as string[]), usLikeKeyboard()]);
      machineCache = { at: Date.now(), machine: asked.then(([apps, usKeyboard]) => ({ apps, usKeyboard })) };
    }
    let alive = true;
    machineCache.machine.then((m) => alive && setMachine(m));
    return () => {
      alive = false;
    };
  }, []);
  return machine;
}

const ADVICE_ICON: Record<AdviceLevel, string> = { good: 'check', note: 'info', warn: 'alert', stop: 'alert' };

function AdviceLine({ advice, onFix }: { advice: Advice; onFix: (accel: string) => void }) {
  return (
    <div className={`advice ${advice.level}`} role={advice.level === 'stop' || advice.level === 'warn' ? 'alert' : undefined}>
      <span className="advice-icon">
        <Icon name={ADVICE_ICON[advice.level]} size={14} />
      </span>
      <span className="advice-text">{advice.text}</span>
      {advice.suggest && (
        <button className="advice-fix" onClick={() => onFix(advice.suggest!)}>
          Use {hotkeyParts(advice.suggest).join(' + ')}
        </button>
      )}
    </div>
  );
}

// Without a label it stacks for first run: a big key, what it'll clash with, then quick picks. With a label it fills a settings card:
// the label and the key share the top row, and the quick picks and any warning get their own full-width row under it.
export function HotkeyInput({ presets, label, sub }: { presets?: boolean; label?: string; sub?: string }) {
  const { prefs, updatePrefs, hotkeyError } = useStore();
  const machine = useMachine();
  const [recording, setRecording] = useState(false);
  const [preview, setPreview] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const ref = useRef<HTMLButtonElement>(null);
  const big = !label;

  const choose = async (accel: string) => {
    setRecording(false);
    setPreview(null);
    setError(await updatePrefs({ hotkey: accel }));
  };

  useEffect(() => {
    if (!recording) return;
    api.pauseHotkey(true).catch(() => {});
    // A right-hand modifier pressed and released on its own becomes the hotkey.
    let loneModifier: string | null = null;
    const onDown = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      if (e.repeat) return;
      const mods = [e.ctrlKey && 'Ctrl', e.altKey && 'Alt', e.shiftKey && 'Shift', e.metaKey && 'Super'].filter(Boolean) as string[];
      if (MOD_CODES.has(e.code)) {
        loneModifier = mods.length === 1 ? e.code : null;
        setPreview(mods.join('+'));
        return;
      }
      loneModifier = null;
      if (e.code === 'Escape' && mods.length === 0) {
        setRecording(false);
        return;
      }
      const single = singleKeyName(e.code);
      if (!mods.length) {
        if (single) choose(single);
        else setError('Esc is kept for cancelling. Pick any other key.');
        return;
      }
      choose([...mods, e.code].join('+'));
    };
    const onUp = (e: KeyboardEvent) => {
      e.preventDefault();
      if (loneModifier && e.code === loneModifier) {
        const name = singleKeyName(loneModifier);
        loneModifier = null;
        if (name) choose(name);
      } else {
        setPreview(null);
      }
    };
    window.addEventListener('keydown', onDown, true);
    window.addEventListener('keyup', onUp, true);
    return () => {
      window.removeEventListener('keydown', onDown, true);
      window.removeEventListener('keyup', onUp, true);
      api.pauseHotkey(false).catch(() => {});
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [recording]);

  const shownError = error ?? hotkeyError;
  const advice: Advice | null = shownError
    ? { level: 'stop', text: shownError, suggest: prefs.hotkey === BEST ? undefined : BEST }
    : machine
      ? adviseHotkey(prefs.hotkey, machine)
      : null;
  // In Settings a good key needs no comment; on first run it's worth the reassurance.
  const showAdvice = !!advice && !recording && (big || advice.level !== 'good');

  const keyButton = (
    <button
      ref={ref}
      className={`hotkey-key ${big ? 'big' : ''} ${recording ? 'recording' : ''}`}
      title={recording ? 'Esc keeps your current hotkey' : 'Change dictation hotkey'}
      onClick={() => {
        setError(null);
        setRecording((r) => !r);
      }}
      onBlur={() => setRecording(false)}
    >
      <span className="sr-only">{recording ? 'Set hotkey' : 'Change hotkey'}</span>
      {recording ? (
        <span className="hotkey-listening">{preview ? <Keys accel={preview} large={big} /> : 'Press any key…'}</span>
      ) : (
        <Keys accel={prefs.hotkey} large={big} />
      )}
    </button>
  );
  const picks = PRESETS.filter((p) => p.accel !== prefs.hotkey);
  const pickButtons = picks.map((p) => {
    const warn = machine && pickWarning(p.accel, machine);
    return (
      <button key={p.accel} className={`preset ${warn ? 'flagged' : ''}`} onClick={() => choose(p.accel)} title={warn ? warn.text : p.note}>
        {hotkeyParts(p.accel).join(' + ')}
        {warn && <span className="preset-flag" aria-label="May clash" />}
      </button>
    );
  });
  const adviceLine = showAdvice && <AdviceLine key={`${prefs.hotkey}:${advice!.text}`} advice={advice!} onFix={choose} />;

  if (label) {
    return (
      <>
        <div className="row-item">
          <div className="grow">
            <div className="label">{label}</div>
            {sub && <div className="sub">{sub}</div>}
          </div>
          {keyButton}
        </div>
        {(presets && picks.length > 0) || showAdvice ? (
          <div className="hotkey-foot">
            {presets && picks.length > 0 && (
              <div className="presets">
                <span className="presets-label">Quick picks</span>
                {pickButtons}
              </div>
            )}
            {adviceLine}
          </div>
        ) : null}
      </>
    );
  }

  return (
    <div className="hotkey-stack">
      <div className="hotkey-main">
        {keyButton}
        <span className="hotkey-hint">{recording ? 'Press the key or combo you want. Esc keeps the old one.' : 'Click the key to change it.'}</span>
      </div>
      {adviceLine}
      {presets && picks.length > 0 && (
        <div className="presets">
          <span className="presets-label">Or use</span>
          {pickButtons}
        </div>
      )}
    </div>
  );
}

// ---- API key editor ---------------------------------------------------------

export function KeyEditor({ id, compact }: { id: ProviderId; compact?: boolean }) {
  const { keys, saveKey, deleteKey, settings } = useStore();
  const p = PROVIDERS[id];
  const saved = keys[id];
  const [editing, setEditing] = useState(!saved);
  const [value, setValue] = useState('');
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);

  useEffect(() => setEditing(!keys[id]), [id, keys]);

  const baseUrl = id === 'custom' ? settings.customBaseUrl : p.baseUrl;

  const submit = async () => {
    if (!inTauri) return;
    setBusy(true);
    setMsg(null);
    try {
      await api.testKey(id, p.api, baseUrl, value);
      await saveKey(id, value);
      setValue('');
      setEditing(false);
      setMsg({ ok: true, text: `Key works. Saved to ${OS.keyStore}.` });
    } catch (e) {
      setMsg({ ok: false, text: String(e) });
    } finally {
      setBusy(false);
    }
  };

  return (
    <div>
      {!compact && (
        <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
          <span className="swatch" style={{ width: 10, height: 10, borderRadius: 3, background: p.hue }} />
          <span style={{ fontWeight: 600, flex: 1 }}>{p.name}</span>
          {saved && !editing && <span className="tag good">Connected</span>}
        </div>
      )}
      {saved && !editing ? (
        <div style={{ display: 'flex', alignItems: 'center', gap: 8, marginTop: compact ? 0 : 10 }}>
          <code className="muted" style={{ flex: 1, fontSize: 13 }}>
            {saved}
          </code>
          <button className="btn quiet" onClick={() => setEditing(true)}>
            Replace
          </button>
          <button
            className="btn quiet danger"
            onClick={() => {
              deleteKey(id);
              setMsg(null);
            }}
          >
            Remove
          </button>
        </div>
      ) : (
        <>
          <div className="key-edit">
            <input
              className="input"
              type="password"
              aria-label={`${p.name} API key`}
              disabled={!inTauri}
              placeholder={!inTauri ? 'Demo only. Keys are disabled.' : p.keyPrefixHint ? `Paste your key (starts with ${p.keyPrefixHint})` : 'Paste your key'}
              value={value}
              autoFocus={compact}
              onChange={(e) => setValue(e.target.value)}
              onKeyDown={(e) => e.key === 'Enter' && value.trim() && submit()}
            />
            <button className="btn primary" disabled={!value.trim() || busy} onClick={submit}>
              {busy ? 'Checking…' : 'Save'}
            </button>
          </div>
          {inTauri && p.keyUrl && (
            <button className="btn quiet" style={{ marginTop: 6, paddingLeft: 0 }} onClick={() => open(p.keyUrl)}>
              Get a {p.name} key <Icon name="external" size={14} />
            </button>
          )}
        </>
      )}
      {msg && <div className={msg.ok ? 'ok' : 'err'} style={{ marginTop: 6 }}>{msg.text}</div>}
    </div>
  );
}

// ---- microphone picker with a live level meter -------------------------------

/** Strips Windows' "Microphone (…)" wrapper so names read like the device. */
function micLabel(name: string): { title: string; sub: string | null } {
  const m = name.match(/^(.*?)\s*\((.+)\)$/);
  return m ? { title: m[2], sub: m[1] } : { title: name, sub: null };
}

const METER_BARS = 24;

function LevelMeter({ active }: { active: boolean }) {
  const bars = useRef<(HTMLSpanElement | null)[]>([]);
  const level = useRef(0);
  const [heard, setHeard] = useState(false);

  useEffect(() => {
    if (!active) return;
    setHeard(false);
    level.current = 0;
    const un = onMicLevel((l) => {
      level.current = l;
      if (l > 0.35) setHeard(true);
    });
    let raf = 0;
    let shown = 0;
    const tick = () => {
      shown += (level.current - shown) * 0.25;
      const lit = Math.round(shown * METER_BARS);
      bars.current.forEach((el, i) => el && el.classList.toggle('lit', i < lit));
      raf = requestAnimationFrame(tick);
    };
    raf = requestAnimationFrame(tick);
    return () => {
      cancelAnimationFrame(raf);
      un.then((f) => f());
    };
  }, [active]);

  return (
    <div className="meter-wrap">
      <div className="meter">
        {Array.from({ length: METER_BARS }, (_, i) => (
          <span key={i} ref={(el) => {
            bars.current[i] = el;
          }} />
        ))}
      </div>
      <span className={heard ? 'ok' : 'faint'} style={{ fontSize: 12.5, minWidth: 120, textAlign: 'right' }}>
        {heard ? 'Sounds good' : 'Say something to test'}
      </span>
    </div>
  );
}

export function MicPicker() {
  const { prefs, updatePrefs, mics, defaultMic, refreshMics } = useStore();
  const [error, setError] = useState<string | null>(null);
  const [testing, setTesting] = useState(false);

  useEffect(() => {
    refreshMics();
  }, [refreshMics]);

  // Keep the chosen mic open while this picker is on screen, and only then:
  // closing the window to the tray lets go of the mic until it opens again.
  useEffect(() => {
    let cancelled = false;
    const start = () => {
      setError(null);
      setTesting(false);
      api
        .micTestStart(prefs.mic)
        .then(() => !cancelled && setTesting(true))
        .catch((e) => !cancelled && setError(String(e)));
    };
    start();
    const un = onMainShown((shown) => {
      if (cancelled) return;
      if (shown) start();
      else {
        setTesting(false);
        api.micTestStop().catch(() => {});
      }
    });
    return () => {
      cancelled = true;
      un.then((f) => f());
      api.micTestStop().catch(() => {});
    };
  }, [prefs.mic]);

  const options = [
    { value: '', name: defaultMic ?? 'System default', isDefault: true },
    ...mics.filter((m) => m !== defaultMic).map((m) => ({ value: m, name: m, isDefault: false })),
  ];
  // A saved mic that's unplugged still shows, so it's clear why the default is used.
  if (prefs.mic && !mics.includes(prefs.mic)) options.push({ value: prefs.mic, name: prefs.mic, isDefault: false });

  return (
    <div className="card list mic-picker">
      {options.map((o) => {
        const { title, sub } = micLabel(o.name);
        const selected = prefs.mic === o.value;
        const missing = !!o.value && !mics.includes(o.value);
        return (
          <button key={o.value || 'default'} aria-pressed={selected} className={`mic-row ${selected ? 'selected' : ''}`} onClick={() => updatePrefs({ mic: o.value })}>
            <span className="radio" />
            <span className="grow">
              <span className="label">{title}</span>
              <span className="sub">
                {o.isDefault ? `Follows your ${OS.system} default` : missing ? 'Not plugged in' : sub}
              </span>
            </span>
            {o.isDefault && <span className="tag">Default</span>}
          </button>
        );
      })}
      <div style={{ padding: '14px 20px' }}>
        {error ? <span className="err">{error}</span> : <LevelMeter active={testing} />}
      </div>
    </div>
  );
}

// ---- macOS accessibility ------------------------------------------------------

/** macOS drops the Accessibility grant when the app's signature changes, and
 *  then CommaBird can neither hear the hotkey nor paste. Say so instead of going quiet. */
export function AccessibilityBanner() {
  const [granted, setGranted] = useState(true);
  useEffect(() => {
    if (!isMac) return;
    let alive = true;
    const check = () => api.accessibilityGranted().then((g) => alive && setGranted(g)).catch(() => {});
    check();
    const id = window.setInterval(check, 3000);
    return () => {
      alive = false;
      window.clearInterval(id);
    };
  }, []);
  if (!isMac || granted) return null;
  return (
    <button className="banner" style={{ width: '100%', textAlign: 'left' }} onClick={() => api.openAccessibilitySettings()}>
      <span style={{ color: 'var(--danger)' }}>
        <Icon name="sliders" />
      </span>
      <div className="grow">
        <div style={{ fontWeight: 600 }}>Allow CommaBird under Accessibility</div>
        <div className="muted" style={{ fontSize: 13 }}>
          The hotkey and pasting are off until it’s allowed. If CommaBird is already in the list, select it, remove it with –, then
          add it again.
        </div>
      </div>
      <Icon name="arrow" />
    </button>
  );
}

// ---- page tabs --------------------------------------------------------------

export type TabDef = { id: string; label: string };

/** Remembers the open tab for each page between visits. */
export function useTab(page: string, tabs: TabDef[]): [string, (id: string) => void] {
  const key = `commabird.tab.${page}`;
  const [tab, setTab] = useState(() => {
    try {
      const saved = localStorage.getItem(key);
      if (saved && tabs.some((t) => t.id === saved)) return saved;
    } catch {
      /* ignore */
    }
    return tabs[0].id;
  });
  const choose = (id: string) => {
    setTab(id);
    try {
      localStorage.setItem(key, id);
    } catch {
      /* ignore */
    }
    document.querySelector('.main')?.scrollTo({ top: 0 });
  };
  return [tab, choose];
}

export function Tabs({ tabs, value, onChange }: { tabs: TabDef[]; value: string; onChange: (id: string) => void }) {
  const refs = useRef<Record<string, HTMLButtonElement | null>>({});
  const [bar, setBar] = useState<{ left: number; width: number } | null>(null);
  useEffect(() => {
    const el = refs.current[value];
    if (!el) return;
    const align = () => setBar({ left: el.offsetLeft, width: el.offsetWidth });
    align();
    const observer = new ResizeObserver(align);
    observer.observe(el);
    return () => observer.disconnect();
  }, [value, tabs.length]);
  const move = (dir: number) => {
    const i = tabs.findIndex((t) => t.id === value);
    const next = tabs[(i + dir + tabs.length) % tabs.length];
    onChange(next.id);
    refs.current[next.id]?.focus();
  };
  return (
    <div className="page-tabs" role="tablist" aria-label="Sections" onKeyDown={(e) => (e.key === 'ArrowRight' ? move(1) : e.key === 'ArrowLeft' ? move(-1) : undefined)}>
      {tabs.map((t) => (
        <button
          key={t.id}
          ref={(el) => {
            refs.current[t.id] = el;
          }}
          role="tab"
          id={`tab-${t.id}`}
          aria-controls={t.id === value ? 'active-panel' : undefined}
          aria-selected={t.id === value}
          tabIndex={t.id === value ? 0 : -1}
          className={t.id === value ? 'on' : ''}
          onClick={() => onChange(t.id)}
        >
          {t.label}
        </button>
      ))}
      {bar && <span className="page-tabs-bar" style={{ transform: `translateX(${bar.left}px)`, width: bar.width }} />}
    </div>
  );
}

/** Google's mark, as its sign-in buttons show it. */
export function GoogleMark() {
  return (
    <svg width="18" height="18" viewBox="0 0 48 48" aria-hidden="true">
      <path fill="#EA4335" d="M24 9.5c3.54 0 6.71 1.22 9.21 3.6l6.85-6.85C35.9 2.38 30.47 0 24 0 14.62 0 6.51 5.38 2.56 13.22l7.98 6.19C12.43 13.72 17.74 9.5 24 9.5z" />
      <path fill="#4285F4" d="M46.98 24.55c0-1.57-.15-3.09-.38-4.55H24v9.02h12.94c-.58 2.96-2.26 5.48-4.78 7.18l7.73 6c4.51-4.18 7.09-10.36 7.09-17.65z" />
      <path fill="#FBBC05" d="M10.53 28.59c-.48-1.45-.76-2.99-.76-4.59s.27-3.14.76-4.59l-7.98-6.19C.92 16.46 0 20.12 0 24c0 3.88.92 7.54 2.56 10.78l7.97-6.19z" />
      <path fill="#34A853" d="M24 48c6.48 0 11.93-2.13 15.89-5.81l-7.73-6c-2.15 1.45-4.92 2.3-8.16 2.3-6.26 0-11.57-4.22-13.47-9.91l-7.98 6.19C6.51 42.62 14.62 48 24 48z" />
    </svg>
  );
}
