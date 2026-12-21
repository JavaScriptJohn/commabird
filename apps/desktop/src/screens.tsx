import { useEffect, useMemo, useRef, useState, useSyncExternalStore, type ReactNode } from 'react';
import {
  CLEANUP_PROVIDERS,
  KEYLESS,
  PROVIDERS,
  STT_PROVIDERS,
  STYLE_LABELS,
  minutesSaved,
  type CleanupStyle,
  type ProviderId,
} from '@commabird/core';
import { open as openDialog } from '@tauri-apps/plugin-dialog';
import { api, inTauri, isLinux, isMac, onAccountChanged, onLocalProgress, OS } from './api';
import { Ask } from './ask';
import { Bird, Voiceprint } from './brand';
import { Perch } from './perch';
import { Diagnostics } from './diagnostics';
import { IgnoredApps } from './ignored';
import { AccessibilityBanner, GoogleMark, HotkeyInput, Icon, KeyEditor, Keys, MicPicker, Tabs, Toggle, useTab, useVoiceState, scrollBehavior } from './components';
import { Insights } from './insights';
import { dictationPlaying, onDictationPlayer, stopDictation, toggleDictation } from './dictplayer';
import type { AccountStatus, AiTools, AppleAiStatus, AppleSpeechStatus, AppStyle, CallSource, Dictation, LlmStatus, LocalModel, Snippet, SyncStatus, SystemAudioPermission } from './api';
import { transcribeModels, useStore } from './store';

// ---- home -------------------------------------------------------------------

function greeting(): string {
  const h = new Date().getHours();
  if (h < 5) return 'Up late';
  if (h < 12) return 'Good morning';
  if (h < 18) return 'Good afternoon';
  return 'Good evening';
}

const HOME_TABS = [
  { id: 'today', label: 'Today' },
  { id: 'stats', label: 'Your stats' },
];

function openTab(page: string, tab: string, go: (page: string) => void) {
  try {
    localStorage.setItem(`commabird.tab.${page}`, tab);
  } catch {
    /* ignore */
  }
  go(page);
}

export function Home({ go }: { go: (page: string) => void }) {
  const { settings, prefs, history, phase, phaseMessage, missingKeys, hotkeyError } = useStore();
  const [tab, setTab] = useTab('home', HOME_TABS);
  const [draft, setDraft] = useState('');
  const draftBox = useRef<HTMLTextAreaElement>(null);
  const today = new Date().toLocaleDateString(undefined, { weekday: 'long', month: 'long', day: 'numeric' });

  const weekAgo = Date.now() - 7 * 24 * 3600 * 1000;
  const week = history.filter((e) => e.createdAt > weekAgo && !e.error);
  const words = week.reduce((n, e) => n + e.words, 0);
  const saved = Math.round(minutesSaved(words));
  const lat = week.filter((e) => e.latencyMs).slice(0, 20);
  const avgLatency = lat.length ? lat.reduce((n, e) => n + (e.latencyMs ?? 0), 0) / lat.length / 1000 : null;

  const stt = PROVIDERS[settings.sttProvider];
  const cleanup = PROVIDERS[settings.cleanupProvider];
  const badge = useVoiceState();
  const clean = settings.cleanupEnabled && settings.style !== 'verbatim';
  const active = phase === 'recording';
  const busy = phase === 'processing';
  const locked = missingKeys.length > 0 || !!hotkeyError;
  const sample = () => {
    if (inTauri || busy) return;
    draftBox.current?.focus();
    api.toggleDictation();
  };

  return (
    <div className="page home">
      <header className="home-heading">
        <div>
          <p className="eyebrow">{today}</p>
          <h1 className="title">{greeting()}</h1>
        </div>
        <Tabs tabs={HOME_TABS} value={tab} onChange={setTab} />
      </header>

      <AccessibilityBanner />
      {inTauri && missingKeys.map((id) => (
        <button key={id} className="banner" style={{ width: '100%', textAlign: 'left' }} onClick={() => openTab('models', 'keys', go)}>
          <span style={{ color: 'var(--danger)' }}>
            <Icon name="key" />
          </span>
          <div className="grow">
            <div style={{ fontWeight: 600 }}>Add your {PROVIDERS[id].name} key</div>
            <div className="muted" style={{ fontSize: 13 }}>
              Dictation is paused until it’s added.
            </div>
          </div>
          <Icon name="arrow" />
        </button>
      ))}
      {hotkeyError && (
        <button className="banner" style={{ width: '100%', textAlign: 'left' }} onClick={() => openTab('settings', 'general', go)}>
          <span style={{ color: 'var(--danger)' }}>
            <Icon name="sliders" />
          </span>
          <div className="grow">
            <div style={{ fontWeight: 600 }}>Pick a different hotkey</div>
            <div className="muted" style={{ fontSize: 13 }}>{hotkeyError}</div>
          </div>
          <Icon name="arrow" />
        </button>
      )}

      {tab === 'today' && (
        <div className="tab-pane" key="today" id="active-panel" role="tabpanel" aria-labelledby="tab-today">
          <section className="hero illustrated" aria-label="Dictation">
            <Perch listening={active} />
            <span className={`pill-badge ${badge.cls}`}>
              <span className={`dot ${badge.cls}`} />
              {badge.text}
            </span>
            <h2>
              {locked ? 'Finish setup to dictate' : busy ? 'Writing your words…' : active ? (
                <>Go ahead, speak <Voiceprint /></>
              ) : (
                <>Hold <Keys accel={prefs.hotkey} large /> to talk</>
              )}
            </h2>
            <div className="hint">
              {locked ? 'Check the message above to get started.' : busy ? 'Your text will appear at the cursor.' : active ? (
                'Let go or tap again to finish. Esc cancels.'
              ) : (
                <>Or tap to start and tap again to finish.{prefs.commandMode && <><br />Double-tap for a command.</>}</>
              )}
            </div>
            <button className="meta" onClick={() => openTab('models', clean ? 'cleanup' : 'stt', go)}>
              <Icon name="sparkle" size={16} />
              {stt.name} · {clean ? `${cleanup.name === stt.name ? '' : cleanup.name + ' · '}${STYLE_LABELS[settings.style].title} cleanup` : 'No cleanup'}
              <Icon name="arrow" size={14} />
            </button>
          </section>
          {phase === 'error' && phaseMessage && <p className="err" role="alert">{phaseMessage}</p>}

          <div className="section-title paired">
            <label htmlFor="practice">Try it here</label>
            {!inTauri && (
              <button className="btn quiet" onClick={sample} disabled={busy || locked}>
                <Icon name={active ? 'check' : 'play'} size={15} />
                {busy ? 'Processing…' : active ? 'Finish sample' : 'Try a sample'}
              </button>
            )}
            {inTauri && draft && <button className="btn quiet" onClick={() => setDraft('')}>Clear</button>}
          </div>
          <div className="scratchpad">
            <Icon name="pen" size={19} />
            <textarea
              ref={draftBox}
              id="practice"
              className="try"
              placeholder="Click here and use your hotkey. Try “Let’s meet at three, no, four tomorrow.”"
              value={draft}
              onChange={(e) => setDraft(e.target.value)}
            />
          </div>

          {history.length > 0 && (
            <>
              <div className="section-title paired">
                <h2>Recent dictations</h2>
                <button className="btn quiet" onClick={() => go('history')}>
                  See all <Icon name="arrow" size={15} />
                </button>
              </div>
              <div className="card list">
                {history.slice(0, 3).map((e) => (
                  <Entry key={e.id} e={e} />
                ))}
              </div>
            </>
          )}
        </div>
      )}
      {tab === 'stats' && (
        <div className="tab-pane" key="stats" id="active-panel" role="tabpanel" aria-labelledby="tab-stats">
          <div className="stats">
            <div className="card stat">
              <div className="v">{words.toLocaleString()}</div>
              <div className="k">Words this week</div>
            </div>
            <div className="card stat">
              <div className="v">{saved}m</div>
              <div className="k">Typing time saved</div>
            </div>
            <div className="card stat">
              <div className="v">{avgLatency ? `${avgLatency.toFixed(1)}s` : '–'}</div>
              <div className="k">Average wait after you stop</div>
            </div>
          </div>

          <Insights history={history} />
        </div>
      )}
    </div>
  );
}

// ---- history ----------------------------------------------------------------

function ago(ts: number): string {
  const s = (Date.now() - ts) / 1000;
  if (s < 60) return 'just now';
  if (s < 3600) return `${Math.floor(s / 60)}m ago`;
  if (s < 86400) return `${Math.floor(s / 3600)}h ago`;
  return new Date(ts).toLocaleDateString(undefined, { month: 'short', day: 'numeric' });
}

/** Words in `edited` that weren't in `original`: likely names CommaBird misheard. */
function newWords(original: string, edited: string, known: string[]): string[] {
  const words = (t: string) => t.match(/[\p{L}\p{N}][\p{L}\p{N}'’.-]*[\p{L}\p{N}]|[\p{L}\p{N}]/gu) ?? [];
  const before = new Set(words(original).map((w) => w.toLowerCase()));
  const skip = new Set(known.map((w) => w.toLowerCase()));
  const out: string[] = [];
  for (const w of words(edited)) {
    const k = w.toLowerCase();
    if (w.length < 2 || before.has(k) || skip.has(k) || out.some((o) => o.toLowerCase() === k)) continue;
    out.push(w);
  }
  return out.slice(0, 6);
}

/** Text with the searched-for words marked. */
function marked(text: string, words: string[]): ReactNode {
  if (!words.length) return text;
  const re = new RegExp(`(${words.map((w) => w.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')).join('|')})`, 'gi');
  return text.split(re).map((part, i) => (i % 2 ? <mark key={i}>{part}</mark> : part));
}

function Entry({ e, words = [], focus }: { e: Dictation; words?: string[]; focus?: number }) {
  const { removeHistory, editHistory, replaceHistory, toast, settings, update } = useStore();
  const [showRaw, setShowRaw] = useState(false);
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState(e.text);
  const [learn, setLearn] = useState<string[]>([]);
  const [retrying, setRetrying] = useState(false);
  const playing = useSyncExternalStore(onDictationPlayer, dictationPlaying) === e.id;
  const box = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (focus) box.current?.scrollIntoView({ behavior: scrollBehavior(), block: 'center' });
  }, [focus]);
  const failed = !!e.error;
  const canRetry = !!e.hasAudio && !e.command;

  const play = () => {
    toggleDictation(e.id).catch((err) => toast(String(err)));
  };
  const retry = async () => {
    setRetrying(true);
    try {
      const next = await api.dictationRetry(e.id);
      replaceHistory(next);
      setDraft(next.text);
      toast('Done. It’s on your clipboard too');
    } catch (err) {
      toast(String(err));
    } finally {
      setRetrying(false);
    }
  };

  const save = () => {
    const text = draft.trim();
    setEditing(false);
    if (!text || text === e.text) return;
    setLearn(newWords(e.text, text, settings.dictionary));
    editHistory(e.id, text);
  };

  return (
    <div ref={box} key={focus} className={`entry ${failed ? 'failed' : ''} ${focus ? 'focus' : ''}`}>
      <div className="body">
        {editing ? (
          <>
            <textarea
              className="input"
              aria-label="Edit dictation"
              style={{ width: '100%', minHeight: 80, padding: 10, resize: 'vertical', fontFamily: 'inherit', lineHeight: 1.5 }}
              value={draft}
              autoFocus
              onChange={(ev) => setDraft(ev.target.value)}
              onKeyDown={(ev) => {
                if (ev.key === 'Enter' && (ev.metaKey || ev.ctrlKey)) save();
                if (ev.key === 'Escape') setEditing(false);
              }}
            />
            <div style={{ display: 'flex', gap: 8, marginTop: 8 }}>
              <button className="btn primary" style={{ height: 32 }} onClick={save}>
                Save
              </button>
              <button className="btn quiet" style={{ height: 32 }} onClick={() => setEditing(false)}>
                Cancel
              </button>
            </div>
          </>
        ) : (
          <div className="text">{failed ? e.error : marked(e.text, words)}</div>
        )}
        {failed && canRetry && (
          <div style={{ display: 'flex', gap: 8, marginTop: 8 }}>
            <button className="btn primary" style={{ height: 30 }} disabled={retrying} onClick={retry}>
              {retrying ? 'Trying again…' : 'Try again'}
            </button>
            <button className="btn quiet" style={{ height: 30 }} onClick={play}>
              {playing ? 'Stop' : 'Play what I said'}
            </button>
          </div>
        )}
        {showRaw && e.raw && e.raw !== e.text && <div className="raw">{e.raw}</div>}
        {learn.length > 0 && (
          <div className="learn">
            <span className="muted">Teach CommaBird the spelling?</span>
            {learn.map((w) => (
              <button
                key={w}
                className="chip add"
                onClick={() => {
                  if (!settings.dictionary.includes(w)) update({ dictionary: [...settings.dictionary, w] });
                  setLearn((l) => l.filter((x) => x !== w));
                  toast(`Added ${w}`);
                }}
              >
                <Icon name="plus" size={13} /> {w}
              </button>
            ))}
            <button className="btn quiet" style={{ height: 26, fontSize: 12.5 }} onClick={() => setLearn([])}>
              No thanks
            </button>
          </div>
        )}
        <div className="foot">
          <span>{ago(e.createdAt)}</span>
          {e.app && <span>{e.app}</span>}
          {e.command && <span className="tag accent">Command</span>}
          {!failed && <span>{e.words} {e.words === 1 ? 'word' : 'words'}</span>}
          {e.latencyMs ? <span>{(e.latencyMs / 1000).toFixed(1)}s</span> : null}
          <div className="actions">
            {!failed && e.hasAudio && (
              <button className={`icon-btn ${playing ? 'on' : ''}`} aria-label={playing ? 'Stop' : 'Play what you said'} title={playing ? 'Stop' : 'Play what you said'} onClick={play}>
                <Icon name={playing ? 'pause' : 'play'} />
              </button>
            )}
            {!failed && canRetry && (
              <button className="icon-btn" aria-label="Try again with today’s settings" title="Try again with today’s settings" disabled={retrying} onClick={retry}>
                <Icon name="retry" />
              </button>
            )}
            {!failed && e.raw && e.raw !== e.text && (
              <button className="icon-btn" aria-label="Show what you said" title="Show what you said" aria-pressed={showRaw} onClick={() => setShowRaw((v) => !v)}>
                <Icon name="eye" />
              </button>
            )}
            {!failed && !editing && (
              <button
                className="icon-btn"
                aria-label="Fix a mistake" title="Fix a mistake"
                onClick={() => {
                  setDraft(e.text);
                  setEditing(true);
                }}
              >
                <Icon name="pen" />
              </button>
            )}
            {!failed && (
              <button
                className="icon-btn copy"
                aria-label="Copy" title="Copy"
                onClick={() => {
                  api.copyText(e.text).then(() => toast('Copied')).catch(() => toast('Couldn’t copy this dictation.'));
                }}
              >
                <Icon name="copy" />
              </button>
            )}
            <button
              className="icon-btn"
              aria-label="Delete" title="Delete"
              onClick={() => {
                if (playing) stopDictation();
                removeHistory(e.id);
              }}
            >
              <Icon name="trash" />
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}

export function History({
  focus,
  onCall,
}: {
  /** A dictation an answer cited, to scroll to and light up (key: a new number each time). */
  focus?: { id: string; key: number } | null;
  /** An answer cited a call or file: open it on Transcribe. */
  onCall?: (s: CallSource) => void;
}) {
  const { history, clearHistory, prefs, updatePrefs } = useStore();
  const [query, setQuery] = useState('');
  const [lit, setLit] = useState<{ id: string; key: number } | null>(null);
  useEffect(() => {
    if (focus) {
      setQuery('');
      setLit(focus);
    }
  }, [focus]);
  const words = useMemo(() => query.toLowerCase().split(/\s+/).filter(Boolean), [query]);
  const shown = useMemo(
    () =>
      words.length
        ? history.filter((e) => {
            const h = `${e.text}\n${e.app ?? ''}`.toLowerCase();
            return !e.error && words.every((w) => h.includes(w));
          })
        : history,
    [history, words],
  );
  const asked = history.some((e) => !e.error && e.text.trim());
  const source = (s: CallSource) => {
    if (s.kind === 'dictation') {
      setQuery('');
      setLit({ id: s.id, key: Date.now() });
    } else onCall?.(s);
  };

  return (
    <div className="page">
      <p className="eyebrow">Kept on this computer only</p>
      <div className="history-title">
        <h1 className="title">History</h1>
        {history.length > 0 && (
          <button className="btn quiet danger" onClick={clearHistory}>
            Clear all
          </button>
        )}
      </div>
      {history.length === 0 ? (
        <div className="card empty">
          <Bird size={82} />
          <h3>Your first words go here</h3>
          <p>
            Press <Keys accel={prefs.hotkey} /> in any app and talk. Your dictations show up here.
          </p>
        </div>
      ) : (
        <>
          {asked && <Ask onSource={source} placeholder="Ask CommaBird about your dictations…" />}
          <div className="history-head">
            <h3 className="section-title">Dictations</h3>
            {history.length > 1 && (
              <label className="tx-search">
                <Icon name="search" size={15} />
                <input
                  value={query}
                  placeholder="Search dictations"
                  aria-label="Search dictations"
                  onChange={(ev) => setQuery(ev.target.value)}
                  onKeyDown={(ev) => ev.key === 'Escape' && setQuery('')}
                />
                {query && (
                  <button className="tx-search-clear" aria-label="Clear the search" onClick={() => setQuery('')}>
                    <Icon name="x" size={13} />
                  </button>
                )}
              </label>
            )}
          </div>
          <div className="card list">
            {shown.map((e) => (
              <Entry key={e.id} e={e} words={words} focus={lit?.id === e.id ? lit.key : undefined} />
            ))}
            {shown.length === 0 && <div className="history-none">No dictation has “{query.trim()}” in it.</div>}
          </div>
        </>
      )}
      <div className="card" style={{ marginTop: 12 }}>
        <div className="row-item">
          <div className="grow">
            <div className="label">Keep the audio of recent dictations</div>
            <div className="sub">
              Keep up to 20 recent recordings here for playback and retry. When off, failed dictations also leave no new recording.
            </div>
          </div>
          <Toggle on={prefs.keepDictationAudio} onChange={(v) => updatePrefs({ keepDictationAudio: v })} label="Keep recent audio" />
        </div>
      </div>
    </div>
  );
}

// ---- models -----------------------------------------------------------------

function ProviderChoice({ id, selected, onClick, models }: { id: ProviderId; selected: boolean; onClick: () => void; models: 'stt' | 'cleanup' }) {
  const { keys } = useStore();
  const p = PROVIDERS[id];
  const note = models === 'stt' ? (p.sttTagline ?? p.tagline) : p.cleanupModels[0]?.label;
  return (
    <button aria-pressed={selected} className={`choice ${selected ? 'selected' : ''}`} onClick={onClick}>
      <div className="name">
        {selected ? <Icon name="check" size={16} /> : <span className="swatch" style={{ background: p.hue }} />}
        {models === 'stt' ? (p.sttName ?? p.name) : p.name}
      </div>
      <span className="corner">
        {KEYLESS.includes(id) ? null : keys[id] ? <span className="tag good">Key added</span> : null}
        {(id === 'local' || id === 'apple') && <span className="tag">Private</span>}
      </span>
      <div className="desc">{note}</div>
    </button>
  );
}

const LANGS: [string, string][] = [
  ['auto', 'Detect automatically'],
  ['en', 'English'],
  ['es', 'Spanish'],
  ['fr', 'French'],
  ['de', 'German'],
  ['it', 'Italian'],
  ['pt', 'Portuguese'],
  ['nl', 'Dutch'],
  ['pl', 'Polish'],
  ['uk', 'Ukrainian'],
  ['ja', 'Japanese'],
  ['ko', 'Korean'],
  ['zh', 'Chinese'],
  ['hi', 'Hindi'],
];

const MODEL_TABS = [
  { id: 'stt', label: 'Speech to text' },
  { id: 'cleanup', label: 'Cleanup' },
  { id: 'keys', label: 'API keys' },
  { id: 'words', label: 'Language & words' },
];

export function Models() {
  const { settings, update, prefs, updatePrefs } = useStore();
  const [tab, setTab] = useTab('models', MODEL_TABS);
  const [word, setWord] = useState('');
  const stt = PROVIDERS[settings.sttProvider];
  const cleanup = PROVIDERS[settings.cleanupProvider];
  const keyIds = [...new Set([settings.sttProvider, ...(settings.cleanupEnabled ? [settings.cleanupProvider] : [])])].filter((id) => !KEYLESS.includes(id));

  const addWord = () => {
    const w = word.trim();
    if (w && !settings.dictionary.includes(w)) update({ dictionary: [...settings.dictionary, w] });
    setWord('');
  };

  return (
    <div className="page">
      <p className="eyebrow">Your keys, your providers</p>
      <h1 className="title">Voice & AI</h1>

      <Tabs tabs={MODEL_TABS} value={tab} onChange={setTab} />
      {tab === 'stt' && (
        <div className="tab-pane" key="stt" id="active-panel" role="tabpanel" aria-labelledby="tab-stt">
          <div className="choices">
            {STT_PROVIDERS.filter((p) => isMac || p.id !== 'apple').map((p) => (
              <ProviderChoice
                key={p.id}
                id={p.id}
                models="stt"
                selected={settings.sttProvider === p.id}
                onClick={() => update({ sttProvider: p.id, sttModel: p.sttModels[0].id })}
              />
            ))}
          </div>
          <div className="card" style={{ marginTop: 12 }}>
            {settings.sttProvider !== 'local' && settings.sttProvider !== 'apple' && (
            <div className="row-item">
              <div className="grow">
                <div className="label">Model</div>
                <div className="sub">{stt.sttModels.find((m) => m.id === settings.sttModel)?.note ?? ' '}</div>
              </div>
              <select aria-label="Speech model" className="select" value={settings.sttModel} onChange={(e) => update({ sttModel: e.target.value })}>
                {stt.sttModels.map((m) => (
                  <option key={m.id} value={m.id}>
                    {m.label}
                  </option>
                ))}
              </select>
            </div>
            )}
            {settings.sttProvider === 'local' && <OfflineModels />}
            {settings.sttProvider === 'apple' && <AppleSpeechRow language={settings.language} />}
            {settings.sttProvider === 'custom' && (
              <div className="row-item">
                <div className="grow">
                  <div className="label">Server address</div>
                  <div className="sub">Any OpenAI-compatible endpoint, like a local Whisper server.</div>
                </div>
                <input aria-label="Server address" className="input" style={{ maxWidth: 280 }} value={settings.customBaseUrl} onChange={(e) => update({ customBaseUrl: e.target.value })} />
              </div>
            )}
          </div>
        </div>
      )}
      {tab === 'cleanup' && (
        <div className="tab-pane" key="cleanup" id="active-panel" role="tabpanel" aria-labelledby="tab-cleanup">
          <div className="card">
            <div className="row-item">
              <Bird size={46} />
              <div className="grow">
                <div className="label">Polish what you say</div>
                <div className="sub">
                  {!settings.cleanupEnabled
                    ? 'Cleanup is off. CommaBird keeps the punctuation from your speech engine.'
                    : settings.style === 'verbatim'
                      ? 'Verbatim skips AI cleanup. Choose Natural below to improve punctuation.'
                      : 'Removes filler words, fixes punctuation and applies spoken corrections.'}
                </div>
              </div>
              <Toggle on={settings.cleanupEnabled} onChange={(v) => update({ cleanupEnabled: v })} label="Cleanup" />
            </div>
          </div>
          {settings.cleanupEnabled && (
            <>
              <div className="choices style-choices">
                {(Object.keys(STYLE_LABELS) as CleanupStyle[]).map((s) => (
                  <button key={s} aria-pressed={settings.style === s} className={`choice ${settings.style === s ? 'selected' : ''}`} onClick={() => update({ style: s })}>
                    <div className="name">{STYLE_LABELS[s].title}{settings.style === s && <Icon name="check" size={16} />}</div>
                    <div className="desc">{STYLE_LABELS[s].body}</div>
                  </button>
                ))}
              </div>
              <div className="card" style={{ marginTop: 12 }}>
                  <div className="row-item">
                    <div className="grow">
                      <div className="label">Cleanup provider</div>
                      <div className="sub">
                        {settings.sttProvider === 'gemini' && settings.cleanupProvider === 'gemini'
                          ? 'Gemini transcribes and polishes in one call.'
                          : settings.cleanupProvider === 'apple'
                            ? 'Runs on your Mac. No key, nothing leaves this computer.'
                            : settings.cleanupProvider === 'local'
                              ? 'A small open model on this computer. Free, private, works offline.'
                              : 'A fast text model tidies the transcript.'}
                      </div>
                    </div>
                    <select
                      className="select"
                      aria-label="Cleanup provider"
                      value={settings.cleanupProvider}
                      onChange={(e) => {
                        const id = e.target.value as ProviderId;
                        update({ cleanupProvider: id, cleanupModel: PROVIDERS[id].cleanupModels[0].id });
                      }}
                    >
                      {CLEANUP_PROVIDERS.filter((p) => (isMac ? p.id !== 'local' : p.id !== 'apple')).map((p) => (
                        <option key={p.id} value={p.id}>
                          {p.name}
                        </option>
                      ))}
                    </select>
                  </div>
                  {settings.cleanupProvider === 'apple' ? (
                    <AppleAiRow />
                  ) : settings.cleanupProvider === 'local' ? (
                    <OfflineModels kind="cleanup" />
                  ) : (
                  <div className="row-item">
                    <div className="grow">
                      <div className="label">Cleanup model</div>
                    </div>
                    <select aria-label="Cleanup model" className="select" value={settings.cleanupModel} onChange={(e) => update({ cleanupModel: e.target.value })}>
                      {cleanup.cleanupModels.map((m) => (
                        <option key={m.id} value={m.id}>
                          {m.label}
                          {m.note ? ` · ${m.note}` : ''}
                        </option>
                      ))}
                    </select>
                  </div>
                  )}
              </div>
            </>
          )}
        </div>
      )}
      {tab === 'keys' && (
        <div className="tab-pane" key="keys" id="active-panel" role="tabpanel" aria-labelledby="tab-keys">
          <div className="card list">
            {keyIds.map((id) => (
              <div key={id} style={{ padding: '18px 20px' }}>
                <KeyEditor id={id} />
              </div>
            ))}
            {keyIds.length === 0 && <div className="row-item muted">Nothing to add. Your current setup doesn’t need a key.</div>}
          </div>
          <p className="faint" style={{ fontSize: 12.5, marginTop: 8 }}>
            Keys are stored in {OS.keyStore} on this computer and only sent to the provider they belong to.
          </p>
        </div>
      )}
      {tab === 'words' && (
        <div className="tab-pane" key="words" id="active-panel" role="tabpanel" aria-labelledby="tab-words">
          <div className="card">
            <div className="row-item">
              <div className="grow">
                <div className="label">Language</div>
                <div className="sub">Setting it helps with short phrases and accents.</div>
              </div>
              <select aria-label="Dictation language" className="select" value={settings.language} onChange={(e) => update({ language: e.target.value })}>
                {LANGS.map(([code, name]) => (
                  <option key={code} value={code}>
                    {name}
                  </option>
                ))}
              </select>
            </div>
            <div style={{ padding: '16px 20px' }}>
              <div className="label" style={{ fontWeight: 600 }}>
                Your words
              </div>
              <div className="sub muted" style={{ fontSize: 13, marginBottom: 10 }}>
                Names and jargon CommaBird should spell your way.
              </div>
              <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6, marginBottom: settings.dictionary.length ? 10 : 0 }}>
                {settings.dictionary.map((w) => (
                  <span key={w} className="chip">
                    {w}
                    <button onClick={() => update({ dictionary: settings.dictionary.filter((x) => x !== w) })} aria-label={`Remove ${w}`}>
                      <Icon name="x" size={14} />
                    </button>
                  </span>
                ))}
              </div>
              <div style={{ display: 'flex', gap: 8 }}>
                <input className="input" placeholder="Add a word, like a name or a product" value={word} onChange={(e) => setWord(e.target.value)} onKeyDown={(e) => e.key === 'Enter' && addWord()} />
                <button className="btn ghost" disabled={!word.trim()} onClick={addWord}>
                  Add
                </button>
              </div>
            </div>
            {!isLinux && (
            <div className="row-item">
              <div className="grow">
                <div className="label">Learn from my fixes</div>
                <div className="sub">
                  When you fix how CommaBird spelled a name or a term right after dictating it, CommaBird offers to add your spelling here. It
                  reads the text box again on your computer and never adds a word without asking.
                </div>
              </div>
              <Toggle on={prefs.learnFixes} onChange={(v) => updatePrefs({ learnFixes: v })} label="Learn from my fixes" />
            </div>
            )}
          </div>
        </div>
      )}
    </div>
  );
}

const APPLE_AI_TEXT: Record<AppleAiStatus, string> = {
  ready: 'Ready. Cleanup runs on this Mac.',
  unsupported: 'Needs macOS 26 or later on an Apple silicon Mac.',
  notEligible: 'This Mac can’t run Apple Intelligence.',
  turnedOff: 'Apple Intelligence is turned off.',
  downloading: 'macOS is still downloading Apple Intelligence.',
  unavailable: 'Apple Intelligence isn’t available right now.',
};

/** Whether Apple Intelligence can clean up right now, with a way to fix it when not. */
function AppleAiRow() {
  const [status, setStatus] = useState<AppleAiStatus | null>(null);
  useEffect(() => {
    const check = () => api.appleAiStatus().then(setStatus).catch(() => setStatus('unavailable'));
    check();
    // Picks up the change when the user comes back from System Settings.
    window.addEventListener('focus', check);
    return () => window.removeEventListener('focus', check);
  }, []);
  if (!status) return null;
  const ready = status === 'ready';
  return (
    <div className="row-item">
      <div className="grow">
        <div className="label">
          On-device model {ready ? <span className="tag good">Ready</span> : <span className="tag">Not ready</span>}
        </div>
        <div className="sub">{ready ? APPLE_AI_TEXT.ready : `${APPLE_AI_TEXT[status]} Until then, dictations are typed as spoken.`}</div>
      </div>
      {(status === 'turnedOff' || status === 'downloading') && (
        <button className="btn ghost" onClick={() => api.openAppleIntelligenceSettings()}>
          Open Settings
        </button>
      )}
    </div>
  );
}

const APPLE_SPEECH_TEXT: Record<AppleSpeechStatus, string> = {
  ready: 'Ready. Speech is turned into text on this Mac.',
  needsDownload: 'macOS needs to download the speech model for your language once.',
  language: 'Apple’s speech engine doesn’t support this language. Pick another under Language & words.',
  unsupported: 'Needs macOS 26 or later on this Mac.',
};

/** Whether Apple's speech engine is ready for the chosen language, with a way to get it ready. */
function AppleSpeechRow({ language }: { language: string }) {
  const { toast } = useStore();
  const [status, setStatus] = useState<AppleSpeechStatus | null>(null);
  const [busy, setBusy] = useState(false);
  const check = () => api.appleSpeechStatus(language).then(setStatus).catch(() => setStatus('unsupported'));
  useEffect(() => {
    check();
  }, [language]);
  const prepare = async () => {
    setBusy(true);
    const ok = await api.appleSpeechPrepare(language).catch(() => false);
    setBusy(false);
    if (!ok) toast('Couldn’t download the speech model. Check your connection and try again.');
    check();
  };
  if (!status) return null;
  const ready = status === 'ready';
  return (
    <div className="row-item">
      <div className="grow">
        <div className="label">
          On-device speech {ready ? <span className="tag good">Ready</span> : <span className="tag">Not ready</span>}
        </div>
        <div className="sub">{APPLE_SPEECH_TEXT[status]} Uses the language set under Language & words.</div>
      </div>
      {status === 'needsDownload' && (
        <button className="btn ghost" disabled={busy} onClick={prepare}>
          {busy ? 'Downloading…' : 'Download'}
        </button>
      )}
    </div>
  );
}

function mb(bytes: number): string {
  return bytes >= 1_000_000_000 ? `${(bytes / 1_000_000_000).toFixed(1)} GB` : `${Math.round(bytes / 1_000_000)} MB`;
}

/**
 * Download, pick and remove offline models: speech models (Parakeet and
 * Whisper) or text models for offline cleanup (llama.cpp).
 */
function OfflineModels({ kind = 'stt' }: { kind?: 'stt' | 'cleanup' }) {
  const { settings, update, toast } = useStore();
  const [models, setModels] = useState<LocalModel[]>([]);
  const [progress, setProgress] = useState<Record<string, number>>({});
  const [error, setError] = useState<string | null>(null);
  const [device, setDevice] = useState<string | null>(null);
  const refresh = () => {
    api.localModels().then(setModels).catch(() => {});
    if (kind === 'cleanup') api.llmStatus().then((s) => setDevice(s.device)).catch(() => {});
  };
  const info = kind === 'stt' ? PROVIDERS.local.sttModels : PROVIDERS.local.cleanupModels;
  const current = kind === 'stt' ? settings.sttModel : settings.cleanupModel;
  const choose = (id: string) => update(kind === 'stt' ? { sttModel: id } : { cleanupModel: id });

  useEffect(() => {
    refresh();
    const un = onLocalProgress((p) => {
      if (!info.some((m) => m.id === p.id)) return;
      if (p.finished || p.error) {
        setProgress((x) => {
          const n = { ...x };
          delete n[p.id];
          return n;
        });
        if (p.error) setError(p.error);
        if (p.finished) toast(kind === 'stt' ? 'Offline model ready' : 'Offline cleanup ready');
        refresh();
      } else {
        setProgress((x) => ({ ...x, [p.id]: p.total ? p.done / p.total : 0 }));
      }
    });
    // The device is known once the first cleanup has run.
    const again = kind === 'cleanup' ? window.setInterval(refresh, 5000) : 0;
    return () => {
      un.then((f) => f());
      window.clearInterval(again);
    };
  }, [kind]);

  const download = (id: string) => {
    setError(null);
    setProgress((x) => ({ ...x, [id]: 0 }));
    choose(id);
    api.localDownload(id).catch((e) => setError(String(e)));
  };

  const note =
    kind === 'cleanup'
      ? device
        ? `Runs on ${device === 'processor' ? 'the processor' : device}. Nothing leaves this computer.`
        : 'Runs on this computer, on the graphics card when it can. Nothing leaves this computer.'
      : !settings.cleanupEnabled || settings.style === 'verbatim'
        ? 'Speech recognition runs on this computer. For help with punctuation, open Cleanup, turn on “Polish what you say” and select Natural.'
        : settings.cleanupProvider === 'local'
          ? 'Your voice never leaves this computer, and cleanup runs here too.'
          : 'Your voice never leaves this computer. Cleanup still uses the provider in the Cleanup tab when you’re online, and is skipped when you’re not.';

  return (
    <>
      {info.map((m) => {
        const local = models.find((x) => x.id === m.id);
        const pct = progress[m.id];
        const busy = pct !== undefined || local?.downloading;
        const chosen = current === m.id;
        return (
          <div className="row-item" key={m.id}>
            <div className="grow">
              <div className="label">
                {m.label} {chosen && local?.downloaded && <span className="tag good">In use</span>}
              </div>
              <div className="sub">{m.note}</div>
              {busy && (
                <div className="progress">
                  <span style={{ width: `${Math.round((pct ?? 0) * 100)}%` }} />
                </div>
              )}
            </div>
            {busy ? (
              <span className="muted" style={{ fontSize: 13 }}>
                {Math.round((pct ?? 0) * 100)}% of {mb(local?.size ?? 0)}
              </span>
            ) : local?.downloaded ? (
              <div style={{ display: 'flex', gap: 8 }}>
                {!chosen && (
                  <button className="btn ghost" onClick={() => choose(m.id)}>
                    Use
                  </button>
                )}
                <button
                  className="btn ghost"
                  onClick={() => api.localDelete(m.id).then(refresh).catch((e) => setError(String(e)))}
                >
                  Remove
                </button>
              </div>
            ) : (
              <button className="btn ghost" onClick={() => download(m.id)}>
                Download
              </button>
            )}
          </div>
        );
      })}
      <div className="row-item muted" style={{ fontSize: 13 }}>
        {error ?? note}
      </div>
    </>
  );
}

// ---- settings ---------------------------------------------------------------

const SETTINGS_TABS = [
  { id: 'general', label: 'General' },
  { id: 'smart', label: 'Smart features' },
  { id: 'games', label: 'Apps & games' },
  { id: 'sync', label: 'Sync' },
  { id: 'system', label: 'System' },
];

const SPEECH_NAMES: Record<string, string> = {
  'parakeet-en': 'Parakeet (English)',
  'parakeet-v3': 'Parakeet (25 languages)',
  'large-v3-turbo': 'Whisper large-v3 turbo',
  'small.en': 'Whisper small',
  'base.en': 'Whisper base',
};
const AI_NAMES: Record<string, string> = { 'gemma-4-e4b': 'Gemma 4 E4B', 'qwen3.5-2b': 'Qwen 3.5 2B' };
const APPLE_AI_PROBLEM: Record<AppleAiStatus, string> = {
  ready: '',
  unsupported: 'Needs Apple Intelligence: macOS 26 or later on an Apple silicon Mac.',
  notEligible: 'This Mac can’t run Apple Intelligence, so calls get no notes.',
  turnedOff: 'Turn on Apple Intelligence in System Settings to get call notes and Ask.',
  downloading: 'macOS is still downloading Apple Intelligence.',
  unavailable: 'Apple Intelligence isn’t available right now.',
};

/**
 * Transcribe (calls, files, their notes and titles, Ask) runs only on this
 * computer, never on a cloud service: the speech model and the AI model it
 * uses, with a download for each that's missing. Mirrors on_device_config
 * in lib.rs.
 */
function TranscribeModels() {
  const { settings, toast } = useStore();
  const [models, setModels] = useState<LocalModel[]>([]);
  const [llm, setLlm] = useState<LlmStatus | null>(null);
  const [appleAi, setAppleAi] = useState<AppleAiStatus | null>(null);
  const [appleSpeech, setAppleSpeech] = useState<AppleSpeechStatus | null>(null);
  const [progress, setProgress] = useState<Record<string, number>>({});
  const [error, setError] = useState<string | null>(null);
  const speechIds = transcribeModels(settings.language);
  const forget = (id: string) =>
    setProgress((x) => {
      const n = { ...x };
      delete n[id];
      return n;
    });
  const refresh = () => {
    api.localModels().then(setModels).catch(() => {});
    if (!isMac) api.llmStatus().then(setLlm).catch(() => {});
  };
  useEffect(() => {
    refresh();
    if (isMac) {
      api.appleAiStatus().then(setAppleAi).catch(() => {});
      api.appleSpeechStatus(settings.language).then(setAppleSpeech).catch(() => {});
    }
    const un = onLocalProgress((p) => {
      if (p.finished || p.error) {
        forget(p.id);
        if (p.error) setError(p.error);
        if (p.finished) toast(`${SPEECH_NAMES[p.id] ?? AI_NAMES[p.id] ?? 'The model'} is ready`);
        refresh();
      } else {
        setProgress((x) => ({ ...x, [p.id]: p.total ? p.done / p.total : 0 }));
      }
    });
    return () => {
      un.then((f) => f());
    };
  }, [settings.language]);
  const byId = (id: string) => models.find((m) => m.id === id);
  const download = (id: string) => {
    setError(null);
    setProgress((x) => ({ ...x, [id]: 0 }));
    api.localDownload(id).catch((e) => {
      forget(id);
      setError(String(e));
    });
  };
  const row = (label: string, sub: string, id: string | null) => {
    const pct = id ? progress[id] : undefined;
    const busy = pct !== undefined || (!!id && !!byId(id)?.downloading);
    return (
      <div className="row-item">
        <div className="grow">
          <div className="label">{label}</div>
          <div className="sub">{sub}</div>
          {busy && (
            <div className="progress">
              <span style={{ width: `${Math.round((pct ?? 0) * 100)}%` }} />
            </div>
          )}
        </div>
        {id && !busy && (
          <button className="btn ghost" onClick={() => download(id)}>
            Download
          </button>
        )}
        {busy && <span className="muted" style={{ fontSize: 13 }}>{Math.round((pct ?? 0) * 100)}%</span>}
      </div>
    );
  };

  const want = speechIds[0];
  const speech = speechIds.find((id) => byId(id)?.downloaded);
  const appleSpeechOk = isMac && (appleSpeech === 'ready' || appleSpeech === 'needsDownload');
  const wantSize = mb(byId(want)?.size ?? 731_357_568);
  const speechSub = speech
    ? `${SPEECH_NAMES[speech]}, on this computer.`
    : appleSpeechOk
      ? `Apple speech for now. ${SPEECH_NAMES[want]} (${wantSize}) hears more of a call.`
      : `Download ${SPEECH_NAMES[want]} (${wantSize}) to record calls and transcribe files.`;

  const picked = settings.cleanupProvider === 'local' && byId(settings.cleanupModel)?.downloaded ? settings.cleanupModel : null;
  const ai = picked ?? ['gemma-4-e4b', 'qwen3.5-2b'].find((id) => byId(id)?.downloaded);
  let aiSub: string;
  let aiDownload: string | null = null;
  if (isMac) {
    aiSub = appleAi === null ? '' : appleAi === 'ready' ? 'Apple Intelligence, on this Mac.' : APPLE_AI_PROBLEM[appleAi];
  } else if (llm && !llm.supported) {
    aiSub = 'No AI model runs on this computer yet, so calls get no notes.';
  } else if (ai) {
    aiSub = `${AI_NAMES[ai] ?? ai}, on this computer.`;
  } else {
    aiSub = `Download Qwen 3.5 2B (${mb(byId('qwen3.5-2b')?.size ?? 1_280_835_840)}) for call notes, titles and Ask.`;
    aiDownload = 'qwen3.5-2b';
  }

  return (
    <>
      <p className="muted" style={{ fontSize: 13, margin: '0 0 10px' }}>
        Calls and files are transcribed, summarized and searched only on this computer. Nothing goes to a cloud service, so it’s free and private.
      </p>
      <div className="card list">
        {row('Speech model', speechSub, speech ? null : want)}
        {row('AI for notes and Ask', aiSub, aiDownload)}
        {error && (
          <div className="row-item">
            <div className="sub" style={{ color: 'var(--danger)' }}>
              {error}
            </div>
          </div>
        )}
      </div>
    </>
  );
}

/** Google Calendar: names calls after the meeting they were part of. */
function CalendarRow() {
  const { toast } = useStore();
  const [email, setEmail] = useState<string | null | undefined>(undefined);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    api.accountStatus().then((account) => {
      if (account.configured) api.calendarStatus().then(setEmail).catch(() => setEmail(null));
    }).catch(() => {});
  }, []);
  if (email === undefined) return null;
  const connect = async () => {
    setBusy(true);
    try {
      setEmail(await api.calendarConnect());
      toast('Google Calendar connected');
    } catch (e) {
      const msg = String(e);
      if (!/cancel/i.test(msg)) toast(msg);
    } finally {
      setBusy(false);
    }
  };
  const disconnect = () => {
    setEmail(null);
    api.calendarDisconnect().catch(() => {});
  };
  return (
    <div className="row-item">
      <div className="grow">
        <div className="label">Name calls from Google Calendar</div>
        <div className="sub">
          {email !== null
            ? `Calls take the name of the meeting on ${email || 'your calendar'} and list who was invited.`
            : 'A call during a meeting on your calendar takes the meeting’s name, and lists who was invited. CommaBird only reads your events.'}
        </div>
        {busy && <div className="sub account-wait">Finish in your browser, then come back here.</div>}
      </div>
      {busy ? (
        <button className="btn ghost" onClick={() => api.accountCancelSignIn().catch(() => {})}>
          Cancel
        </button>
      ) : email !== null ? (
        <button className="btn quiet" onClick={disconnect}>
          Disconnect
        </button>
      ) : (
        <button className="btn ghost google" onClick={connect}>
          <GoogleMark />
          Connect
        </button>
      )}
    </div>
  );
}

/** Whether what the speakers play is taken out of the mic, and on a Mac the
 *  way to allow it (System Audio Recording). */
function SpeakerSoundRow() {
  const [permission, setPermission] = useState<SystemAudioPermission | null>(null);
  useEffect(() => {
    let alive = true;
    const check = () => api.systemAudioPermission().then((p) => alive && setPermission(p)).catch(() => {});
    check();
    const id = window.setInterval(check, 2000);
    return () => {
      alive = false;
      window.clearInterval(id);
    };
  }, []);
  if (permission === null || permission === 'unsupported') return null;
  const why = 'A video or music playing in the background is taken out of your mic, so CommaBird types what you say, not what it says.';
  return (
    <div className="row-item">
      <div className="grow">
        <div className="label">Ignore what your speakers play</div>
        <div className="sub">
          {why}
          {permission === 'unknown' && ' CommaBird needs your Mac’s System Audio Recording permission for this.'}
          {permission === 'denied' &&
            ' Your Mac isn’t letting CommaBird hear its sound. Turn CommaBird on under System Audio Recording Only in Screen & System Audio Recording.'}
        </div>
      </div>
      {permission === 'granted' ? (
        <span className="muted" style={{ fontSize: 13 }}>
          On
        </span>
      ) : (
        <button className="btn quiet" style={{ height: 32 }} onClick={() => api.requestSystemAudio()}>
          {permission === 'denied' ? 'Open Settings' : 'Allow'}
        </button>
      )}
    </div>
  );
}

function LiveDictation({ go }: { go: (page: string) => void }) {
  const { settings, prefs, updatePrefs, chunkApis } = useStore();
  const speech = PROVIDERS[settings.sttProvider];
  if (!chunkApis.includes(speech.api)) {
    const name = speech.id === 'local' ? 'Your offline model' : speech.sttName ?? speech.name;
    const options = STT_PROVIDERS.filter((p) => chunkApis.includes(p.api)).map((p) => p.sttName ?? p.name);
    return (
      <div className="row-item">
        <div className="grow">
          <div className="label">Text appears when you stop</div>
          <div className="sub">
            {name} transcribes the whole recording at once. For live typing or a preview, choose{' '}
            {new Intl.ListFormat('en', { type: 'disjunction' }).format(options)}.
          </div>
        </div>
        <button className="btn quiet" style={{ height: 32 }} onClick={() => openTab('models', 'stt', go)}>
          Voice &amp; AI
        </button>
      </div>
    );
  }
  return (
    <>
      <div className="row-item">
        <div className="grow">
          <div className="label">Type as you talk</div>
          <div className="sub">
            Words appear at your cursor during pauses in longer dictations.{' '}
            {isLinux
              ? 'CommaBird adds the last words when you stop and saves the polished version in History.'
              : 'With cleanup on, CommaBird can replace the draft if it still matches the text at your cursor. If it can’t verify the field before typing, it waits and pastes the finished text once.'}
            {!isMac && ' If you hold Alt or the Windows key, typing waits until you let go.'}
          </div>
        </div>
        <Toggle on={prefs.liveTyping} onChange={(v) => updatePrefs({ liveTyping: v })} label="Type as you talk" />
      </div>
      {!prefs.liveTyping && (
        <div className="row-item">
          <div className="grow">
            <div className="label">Live preview</div>
            <div className="sub">Show your words in the pill as you talk. Uses a few extra transcription calls.</div>
          </div>
          <Toggle on={prefs.livePreview} onChange={(v) => updatePrefs({ livePreview: v })} label="Live preview" />
        </div>
      )}
    </>
  );
}

export function Settings({ go }: { go: (page: string) => void }) {
  const { prefs, updatePrefs, version, toast } = useStore();
  const [tab, setTab] = useTab('settings', SETTINGS_TABS);
  return (
    <div className="page">
      <p className="eyebrow">How CommaBird behaves</p>
      <h1 className="title">Settings</h1>
      <AccessibilityBanner />

      <Tabs tabs={SETTINGS_TABS} value={tab} onChange={setTab} />
      {tab === 'general' && (
        <div className="tab-pane" key="general" id="active-panel" role="tabpanel" aria-labelledby="tab-general">
          <h3 className="section-title">Hotkey</h3>
          <div className="card">
            <HotkeyInput
              presets
              label="Dictation hotkey"
              sub="Tap to start and stop, or hold to talk. Click the key to pick any other key or combo."
            />
          </div>
          <h3 className="section-title">Microphone</h3>
          <MicPicker />
          <h3 className="section-title">Sound from your speakers</h3>
          <div className="card list">
            <SpeakerSoundRow />
            <div className="row-item">
              <div className="grow">
                <div className="label">Mute while dictating</div>
                <div className="sub">
                  Mutes your computer’s sound while you dictate and turns it back on as soon as you stop. Videos and music keep playing, silently.
                </div>
              </div>
              <Toggle on={prefs.muteWhileDictating} onChange={(v) => updatePrefs({ muteWhileDictating: v })} label="Mute while dictating" />
            </div>
          </div>
          <h3 className="section-title">While you talk</h3>
          <div className="card list">
            <div className="row-item">
              <div className="grow">
                <div className="label">Start and stop sounds</div>
                <div className="sub">A soft chime so you know CommaBird is listening.</div>
              </div>
              <Toggle on={prefs.sounds} onChange={(v) => updatePrefs({ sounds: v })} label="Sounds" />
            </div>
            <LiveDictation go={go} />
            <div className="row-item">
              <div className="grow">
                <div className="label">Fit what’s already on screen</div>
                <div className="sub">
                  CommaBird looks at the text just before your cursor. In the middle of a sentence it starts in lower case and adds the space, and names
                  like “Priya” or “parseConfig” come out spelled the same way. Only a short list of names is sent, never the text.
                </div>
              </div>
              <Toggle on={prefs.screenContext} onChange={(v) => updatePrefs({ screenContext: v })} label="Fit what’s already on screen" />
            </div>
          </div>
          <h3 className="section-title">Pasting</h3>
          <div className="card list">
            <div className="row-item">
              <div className="grow">
                <div className="label">Keep my clipboard</div>
                <div className="sub">CommaBird pastes through the clipboard, then puts back what you had copied.</div>
              </div>
              <Toggle on={prefs.restoreClipboard} onChange={(v) => updatePrefs({ restoreClipboard: v })} label="Restore clipboard" />
            </div>
            <div className="row-item">
              <div className="grow">
                <div className="label">Add a space after</div>
                <div className="sub">So your next dictation doesn’t run into the last one.</div>
              </div>
              <Toggle on={prefs.trailingSpace} onChange={(v) => updatePrefs({ trailingSpace: v })} label="Add a space after" />
            </div>
          </div>
          <h3 className="section-title">Calls</h3>
          <div className="card list">
            <div className="row-item">
              <div className="grow">
                <div className="label">Offer to record calls</div>
                <div className="sub">When Discord, Zoom, Teams, Slack or a browser starts using your mic, a small card asks whether to record the call.</div>
              </div>
              <Toggle on={prefs.offerCalls} onChange={(v) => updatePrefs({ offerCalls: v })} label="Offer to record calls" />
            </div>
            {prefs.neverOfferApps.length > 0 && (
              <div className="row-item">
                <div className="grow">
                  <div className="label">Never offered for</div>
                  <div className="sub">You picked Never on the card for these. Remove one to be asked again.</div>
                  <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6, marginTop: 10 }}>
                    {prefs.neverOfferApps.map((a) => (
                      <span key={a} className="chip">
                        {a}
                        <button onClick={() => updatePrefs({ neverOfferApps: prefs.neverOfferApps.filter((x) => x !== a) })} aria-label={`Ask about ${a} again`}>
                          <Icon name="x" size={14} />
                        </button>
                      </span>
                    ))}
                  </div>
                </div>
              </div>
            )}
            <div className="row-item">
              <div className="grow">
                <div className="label">Stop when the call ends</div>
                <div className="sub">Recording stops a few seconds after the call app lets go of your mic.</div>
              </div>
              <Toggle on={prefs.stopAfterCall} onChange={(v) => updatePrefs({ stopAfterCall: v })} label="Stop when the call ends" />
            </div>
            <div className="row-item">
              <div className="grow">
                <div className="label">Summarize each call</div>
                <div className="sub">Key points, decisions and action items, and a title that says what the call was about. Written on this computer.</div>
              </div>
              <Toggle on={prefs.callNotes} onChange={(v) => updatePrefs({ callNotes: v })} label="Summarize each call" />
            </div>
            <CalendarRow />
          </div>
          <h3 className="section-title">Transcribe</h3>
          <TranscribeModels />
        </div>
      )}
      {tab === 'smart' && (
        <div className="tab-pane" key="smart" id="active-panel" role="tabpanel" aria-labelledby="tab-smart">
          <h3 className="section-title">Commands</h3>
          <CommandMode />
          <h3 className="section-title">Style per app</h3>
          <PerAppStyle />
          <h3 className="section-title">Snippets</h3>
          <Snippets />
          <h3 className="section-title">Your AI tools</h3>
          <AiToolsCard />
        </div>
      )}
      {tab === 'games' && (
        <div className="tab-pane" key="games" id="active-panel" role="tabpanel" aria-labelledby="tab-games">
          <h3 className="section-title">Ignored apps</h3>
          <IgnoredApps />
          <h3 className="section-title">Games</h3>
          <GameMode />
        </div>
      )}
      {tab === 'sync' && (
        <div className="tab-pane" key="sync" id="active-panel" role="tabpanel" aria-labelledby="tab-sync">
          <AccountSync />
        </div>
      )}
      {tab === 'system' && (
        <div className="tab-pane" key="system" id="active-panel" role="tabpanel" aria-labelledby="tab-system">
          <h3 className="section-title">System</h3>
          <div className="card list">
            <div className="row-item">
              <div className="grow">
                <div className="label">CommaBird Source {version}</div>
                <div className="sub">This build has its own settings and history. It will never install official updates.</div>
              </div>
            </div>
            {isMac && (
              <div className="row-item">
                <div className="grow">
                  <div className="label">Hide the Dock icon</div>
                  <div className="sub">This also hides CommaBird from ⌘Tab on this Mac. Click the bird in the menu bar to reopen the window.</div>
                </div>
                <Toggle
                  label="Hide the Dock icon"
                  on={prefs.hideDockIcon}
                  onChange={async (hideDockIcon) => {
                    const error = await updatePrefs({ hideDockIcon });
                    if (error) toast(error);
                  }}
                />
              </div>
            )}
            <div className="row-item">
              <div className="grow">
                <div className="label">Runs in the background</div>
                <div className="sub">Closing this window keeps CommaBird Source running in the {OS.tray}. Quit from the {OS.tray} icon.</div>
              </div>
            </div>
          </div>
          <h3 className="section-title">Troubleshooting</h3>
          <Diagnostics />
        </div>
      )}
    </div>
  );
}

const STYLE_NAMES: Record<CleanupStyle, string> = {
  natural: 'Natural',
  polished: 'Polished',
  casual: 'Casual',
  verbatim: 'Exact words',
};

/** CommaBird for your AI tools: Claude, Cursor and other MCP apps can search
 *  what you've said, through `commabird-source --mcp` on this computer. */
function AiToolsCard() {
  const { prefs, updatePrefs, toast } = useStore();
  const [status, setStatus] = useState<AiTools | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const load = () => api.aiToolsStatus().then(setStatus).catch(() => {});
  useEffect(() => {
    load();
  }, []);
  const set = async (id: string, name: string, remove: boolean) => {
    setBusy(id);
    try {
      await api.aiToolsSet(id, remove);
      toast(remove ? `Taken out of ${name}` : `Added. Quit and reopen ${name} to use it`);
      await load();
    } catch (e) {
      toast(String(e));
    } finally {
      setBusy(null);
    }
  };
  const quoted = status?.command.includes(' ') ? `"${status.command}"` : (status?.command ?? '');
  const copy = (text: string, what: string) => {
    api.copyText(text);
    toast(`${what} copied`);
  };
  const sharing = prefs.mcpCalls || prefs.mcpDictations;
  return (
    <div className="card list">
      <div className="row-item">
        <div className="grow">
          <div className="label">Let your AI apps look things up</div>
          <div className="sub">
            Ask Claude or Cursor things like “What did Mara say about pricing?” and they search your calls here on this computer. CommaBird
            sends nothing anywhere itself, but what an app reads goes to its own AI, so add only apps you trust. They can’t change
            anything.
          </div>
        </div>
      </div>
      {status?.apps.map((a) => (
        <div className="row-item" key={a.id}>
          <div className="grow">
            <div className="label">{a.name}</div>
            <div className="sub">
              {!a.installed
                ? 'Not on this computer.'
                : a.added
                  ? `Added. If ${a.name} was open, quit and reopen it.`
                  : `Adds CommaBird to ${a.name}’s list of tools.`}
            </div>
          </div>
          {a.installed &&
            (a.added ? (
              <button className="btn quiet" style={{ height: 32 }} disabled={busy === a.id} onClick={() => set(a.id, a.name, true)}>
                Remove
              </button>
            ) : (
              <button className="btn primary" style={{ height: 32 }} disabled={busy === a.id || !sharing} onClick={() => set(a.id, a.name, false)}>
                {busy === a.id ? 'Adding…' : `Add to ${a.name}`}
              </button>
            ))}
        </div>
      ))}
      <div className="row-item">
        <div className="grow">
          <div className="label">Calls and transcribed files</div>
          <div className="sub">Their words, who said what, and their summaries.</div>
        </div>
        <Toggle on={prefs.mcpCalls} onChange={(v) => updatePrefs({ mcpCalls: v })} label="Share calls with AI apps" />
      </div>
      <div className="row-item">
        <div className="grow">
          <div className="label">Dictations</div>
          <div className="sub">The messages and notes you’ve dictated into other apps. Off unless you turn it on.</div>
        </div>
        <Toggle on={prefs.mcpDictations} onChange={(v) => updatePrefs({ mcpDictations: v })} label="Share dictations with AI apps" />
      </div>
      {status && status.command && (
        <div className="row-item">
          <div className="grow" style={{ minWidth: 0 }}>
            <div className="label">Another app</div>
            <div className="sub">Any app that takes MCP servers can start CommaBird with this command.</div>
            <div className="sub mono-line" title={`${quoted} --mcp`}>
              {quoted} --mcp
            </div>
          </div>
          <div style={{ display: 'flex', gap: 6, flex: 'none' }}>
            <button className="btn quiet" style={{ height: 32 }} onClick={() => copy(`${quoted} --mcp`, 'Command')}>
              Copy
            </button>
            <button className="btn quiet" style={{ height: 32 }} onClick={() => copy(`claude mcp add --scope user commabird-source -- ${quoted} --mcp`, 'Claude Code command')}>
              For Claude Code
            </button>
          </div>
        </div>
      )}
    </div>
  );
}

function CommandMode() {
  const { prefs, updatePrefs } = useStore();
  const shiftInHotkey = prefs.hotkey.includes('Shift');
  return (
    <div className="card list">
      <div className="row-item">
        <div className="grow">
          <div className="label">Commands: double-tap your hotkey</div>
          <div className="sub">
            Select text, double-tap your hotkey (or hold <Keys accel="Shift" /> while you press it), then say what to do: “make this
            friendlier”, “turn this into bullets”, “translate to Spanish”. With nothing selected, ask for something to write: “reply that
            I’ll be there at 3”. Tap twice and keep holding to talk, or tap twice and tap again when you’re done.
          </div>
          {shiftInHotkey && (
            <div className="sub" style={{ marginTop: 6 }}>
              Your hotkey already uses Shift, so double-tap it for commands.
            </div>
          )}
        </div>
        <Toggle on={prefs.commandMode} onChange={(v) => updatePrefs({ commandMode: v })} label="Command mode" />
      </div>
      <div className="row-item">
        <div className="grow">
          <div className="label">Edit as you talk</div>
          <div className="sub">
            {isLinux
              ? 'Use your editor’s Undo to take back a dictation on Linux. '
              : 'Say “scratch that” or “undo” on its own to remove the last dictation. CommaBird first checks that the same words are still at your cursor in the same field. '}
            Say “new paragraph” or “new line” to break the text,
            and “bullet” before each item for a list. “Delete that” in the middle of a sentence drops the part before it.
          </div>
        </div>
      </div>
    </div>
  );
}

const GAME_MODES: { id: 'pause' | 'chat' | 'off'; name: string; desc: string }[] = [
  { id: 'pause', name: 'Step aside', desc: 'Your hotkey goes to the game. No pill, no sounds.' },
  { id: 'chat', name: 'Game chat', desc: 'Open the chat, then use your hotkey. Typed key by key, short and casual.' },
  { id: 'off', name: 'Off', desc: 'Games are treated like any other app.' },
];

function GameMode() {
  const { prefs, updatePrefs } = useStore();
  return (
    <div className="card pad">
      <div className="label" style={{ fontWeight: 600 }}>
        When a game is in front
      </div>
      <div className="sub muted" style={{ fontSize: 13, margin: '2px 0 12px' }}>
        CommaBird spots full-screen games and anything installed through Steam, Epic, Xbox, Battle.net and the like. Switch to game chat from the{' '}
        {OS.tray} menu any time.
      </div>
      <div className="choices" style={{ gridTemplateColumns: 'repeat(3, 1fr)' }}>
        {GAME_MODES.map((m) => (
          <button key={m.id} className={`choice ${prefs.gameMode === m.id ? 'selected' : ''}`} onClick={() => updatePrefs({ gameMode: m.id })}>
            <div className="name">{m.name}</div>
            <div className="desc">{m.desc}</div>
          </button>
        ))}
      </div>
      {prefs.gameMode === 'chat' && (
        <div className="row-item" style={{ padding: '14px 0 0', border: 0 }}>
          <div className="grow">
            <div className="label">Press Enter to send</div>
            <div className="sub">Sends the message as soon as it’s typed. Leave off to check it first.</div>
          </div>
          <Toggle on={prefs.gameChatSend} onChange={(v) => updatePrefs({ gameChatSend: v })} label="Press Enter to send" />
        </div>
      )}
    </div>
  );
}

function initials(a: AccountStatus): string {
  const from = (a.name || a.email || '?').trim();
  const parts = from.split(/[\s@.]+/).filter(Boolean);
  return ((parts[0]?.[0] ?? '?') + (a.name && parts[1] ? parts[1][0] : '')).toUpperCase();
}

/** Settings > Sync: the CommaBird account, or a cloud drive folder without one. */
function AccountSync() {
  const { prefs, updatePrefs, toast } = useStore();
  const [account, setAccount] = useState<AccountStatus | null>(null);
  const [busy, setBusy] = useState<'in' | 'sync' | 'out' | 'delete' | null>(null);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [, tick] = useState(0);

  useEffect(() => {
    api.accountStatus().then(setAccount).catch(() => {});
    const un = onAccountChanged(setAccount);
    // Keeps "Synced 2m ago" honest while the tab is open.
    const id = window.setInterval(() => tick((n) => n + 1), 30_000);
    return () => {
      un.then((f) => f());
      window.clearInterval(id);
    };
  }, []);

  if (!account) return null;
  if (!account.configured) return <SyncSettings />;

  const signIn = async () => {
    setBusy('in');
    try {
      setAccount(await api.accountSignIn());
      toast('Signed in');
    } catch (e) {
      const msg = String(e);
      if (!/cancel/i.test(msg)) toast(msg);
      setAccount(await api.accountStatus().catch(() => account));
    } finally {
      setBusy(null);
    }
  };

  if (!account.email) {
    const waiting = busy === 'in' || account.signingIn;
    return (
      <>
        <div className="card list">
          <div className="row-item account-hero">
            <div className="grow">
              <div className="label">Use CommaBird the same way on every computer</div>
              <div className="sub">
                Sign in with Google, then sign in on your other computers. Your Voice &amp; AI choices, words, snippets and styles per app follow
                you. Hotkey, microphone and history stay on each computer.
              </div>
              {waiting && <div className="sub account-wait">Finish signing in in your browser, then come back here.</div>}
              {account.error && !waiting && (
                <div className="sub" style={{ color: 'var(--danger)', marginTop: 4 }}>
                  {account.error}
                </div>
              )}
            </div>
            {waiting ? (
              <button className="btn ghost" onClick={() => api.accountCancelSignIn().catch(() => {})}>
                Cancel
              </button>
            ) : (
              <button className="btn ghost google" onClick={signIn}>
                <GoogleMark />
                Sign in with Google
              </button>
            )}
          </div>
        </div>
        <h3 className="section-title">Or sync through a cloud drive folder</h3>
        <SyncSettings />
      </>
    );
  }

  return (
    <div className="card list">
      <div className="row-item">
        <div className="avatar" aria-hidden="true">
          {initials(account)}
        </div>
        <div className="grow">
          <div className="label">{account.name ?? account.email}</div>
          <div className="sub">
            {account.name ? `${account.email} · ` : ''}
            {account.error ? (
              <span style={{ color: 'var(--danger)' }}>{account.error}</span>
            ) : account.lastSync ? (
              `Synced ${ago(account.lastSync)}`
            ) : (
              'Syncing…'
            )}
          </div>
        </div>
        <button
          className="btn ghost"
          disabled={busy !== null}
          onClick={async () => {
            setBusy('sync');
            const s = await api.accountSyncNow().catch(() => null);
            setBusy(null);
            if (s) {
              setAccount(s);
              toast(s.error ?? 'Up to date');
            }
          }}
        >
          {busy === 'sync' ? 'Syncing…' : 'Sync now'}
        </button>
        <button
          className="btn quiet"
          disabled={busy !== null}
          onClick={async () => {
            setBusy('out');
            const s = await api.accountSignOut().catch(() => null);
            setBusy(null);
            if (s) setAccount(s);
          }}
        >
          Sign out
        </button>
      </div>
      <div className="row-item">
        <div className="grow">
          <div className="label">Sync my API keys too</div>
          <div className="sub">
            Every computer you sign in on gets your keys, so there’s nothing to paste again. This copies keys to the configured account service. Turning this off removes them
            from your account; each computer keeps the keys it has.
          </div>
        </div>
        <Toggle on={prefs.syncKeys} onChange={(v) => updatePrefs({ syncKeys: v })} label="Sync my API keys too" />
      </div>
      <div className="row-item">
        <div className="sub" style={{ marginTop: 0 }}>
          Synced: Voice &amp; AI choices, words, snippets and styles per app. Stays on this computer: hotkey, microphone, history and the rest of
          Settings.
          {prefs.syncFolder ? ' Your cloud drive folder sync is paused while you’re signed in.' : ''}
        </div>
      </div>
      <div className="row-item">
        <div className="grow">
          <div className="label">Delete my account</div>
          <div className="sub">
            {confirmDelete
              ? 'This removes everything CommaBird keeps in your account, on every computer. This computer keeps its own settings and keys.'
              : 'Removes your synced data and your CommaBird account for good.'}
          </div>
        </div>
        {confirmDelete && (
          <button className="btn quiet" disabled={busy !== null} onClick={() => setConfirmDelete(false)}>
            Keep it
          </button>
        )}
        <button
          className="btn quiet danger"
          disabled={busy !== null}
          onClick={async () => {
            if (!confirmDelete) return setConfirmDelete(true);
            setBusy('delete');
            try {
              setAccount(await api.accountDelete());
              toast('Account deleted');
            } catch (e) {
              toast(String(e));
            } finally {
              setBusy(null);
              setConfirmDelete(false);
            }
          }}
        >
          {busy === 'delete' ? 'Deleting…' : confirmDelete ? 'Delete for good' : 'Delete…'}
        </button>
      </div>
    </div>
  );
}

function SyncSettings() {
  const { prefs, updatePrefs, toast } = useStore();
  const [status, setStatus] = useState<SyncStatus | null>(null);
  const [busy, setBusy] = useState(false);
  const refresh = () => api.syncStatus().then(setStatus).catch(() => {});
  useEffect(() => {
    refresh();
  }, [prefs.syncFolder]);

  const use = async (folder: string) => {
    const err = await updatePrefs({ syncFolder: folder });
    if (err) toast(err);
    else if (folder) toast('Syncing');
    window.setTimeout(refresh, 1500);
  };
  const choose = async () => {
    if (!inTauri) return use('C:\\Users\\you\\OneDrive');
    const picked = await openDialog({ directory: true, title: 'Choose a folder your cloud drive syncs' });
    if (typeof picked === 'string') use(picked);
  };

  if (prefs.syncFolder) {
    return (
      <div className="card list">
        <div className="row-item">
          <div className="grow">
            <div className="label" style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
              Syncing{' '}
              {status?.error ? <span className="tag">Paused</span> : <span className="tag good">On</span>}
            </div>
            <div className="sub" style={{ wordBreak: 'break-all' }}>
              {prefs.syncFolder}
            </div>
            {status?.error && (
              <div className="sub" style={{ color: 'var(--danger)', marginTop: 4 }}>
                {status.error}
              </div>
            )}
          </div>
          <button
            className="btn ghost"
            disabled={busy}
            onClick={async () => {
              setBusy(true);
              const err = await api.syncNow().catch((e) => String(e));
              setBusy(false);
              toast(err ? err : 'Up to date');
              refresh();
            }}
          >
            {busy ? 'Syncing…' : 'Sync now'}
          </button>
          <button className="btn quiet" onClick={() => use('')}>
            Turn off
          </button>
        </div>
        <div className="row-item">
          <div className="sub" style={{ marginTop: 0 }}>
            Your words, snippets and per-app styles stay the same on every computer that picks this folder. API keys and history stay on this
            computer.
          </div>
        </div>
      </div>
    );
  }

  return (
    <div className="card list">
      <div className="row-item">
        <div className="grow">
          <div className="label">Keep my words, snippets and styles in sync</div>
          <div className="sub">
            Choose a synced folder on each computer. This build stores words, snippets and app styles under “CommaBird Source”.
            This file excludes provider keys and history.
          </div>
        </div>
        <button className="btn ghost" onClick={choose}>
          Choose folder…
        </button>
      </div>
      {status?.suggestions.map(([label, path]) => (
        <div key={path} className="row-item">
          <div className="grow">
            <div className="label">{label}</div>
            <div className="sub" style={{ wordBreak: 'break-all' }}>
              {path}
            </div>
          </div>
          <button className="btn ghost" onClick={() => use(path)}>
            Use this
          </button>
        </div>
      ))}
    </div>
  );
}

function PerAppStyle() {
  const { prefs, updatePrefs, history, settings } = useStore();
  // Apps you've dictated into, most recent first, plus any with a rule.
  const apps = new Map<string, { name: string; guess?: CleanupStyle }>();
  for (const e of history) {
    if (e.appId && e.app && !apps.has(e.appId)) apps.set(e.appId, { name: e.app, guess: e.command ? undefined : e.style });
  }
  for (const r of prefs.appStyles) if (!apps.has(r.app)) apps.set(r.app, { name: r.name });
  const rows = [...apps.entries()].slice(0, 12);

  const setRule = (app: string, name: string, style: string) => {
    const rest = prefs.appStyles.filter((r) => r.app !== app);
    updatePrefs({ appStyles: style === 'auto' ? rest : [...rest, { app, name, style: style as AppStyle['style'] }] });
  };

  return (
    <div className="card list">
      <div className="row-item">
        <div className="grow">
          <div className="label">Match the app</div>
          <div className="sub">
            Casual in chat apps, polished in email, exact words in code editors and terminals. Everywhere else uses{' '}
            {STYLE_NAMES[settings.style]}.
          </div>
        </div>
        <Toggle on={prefs.perAppStyle} onChange={(v) => updatePrefs({ perAppStyle: v })} label="Per-app style" />
      </div>
      {prefs.perAppStyle &&
        (rows.length === 0 ? (
          <div className="row-item">
            <div className="sub">Apps you dictate into will show up here, so you can pick a style for each one.</div>
          </div>
        ) : (
          rows.map(([id, a]) => {
            const rule = prefs.appStyles.find((r) => r.app === id);
            return (
              <div className="row-item" key={id}>
                <div className="grow">
                  <div className="label" style={{ fontWeight: 500 }}>
                    {a.name}
                  </div>
                </div>
                <select aria-label={`Cleanup for ${a.name}`} className="select" style={{ width: 170 }} value={rule?.style ?? 'auto'} onChange={(ev) => setRule(id, a.name, ev.target.value)}>
                  <option value="auto">Auto{a.guess ? ` (${STYLE_NAMES[a.guess]})` : ''}</option>
                  {(Object.keys(STYLE_NAMES) as CleanupStyle[]).map((st) => (
                    <option key={st} value={st}>
                      {STYLE_NAMES[st]}
                    </option>
                  ))}
                </select>
              </div>
            );
          })
        ))}
    </div>
  );
}

function Snippets() {
  const { prefs, updatePrefs } = useStore();
  const [trigger, setTrigger] = useState('');
  const [text, setText] = useState('');
  const add = () => {
    if (!trigger.trim() || !text.trim()) return;
    const rest = prefs.snippets.filter((s) => s.trigger.toLowerCase() !== trigger.trim().toLowerCase());
    updatePrefs({ snippets: [...rest, { trigger: trigger.trim(), text }] });
    setTrigger('');
    setText('');
  };
  const remove = (s: Snippet) => updatePrefs({ snippets: prefs.snippets.filter((x) => x !== s) });
  return (
    <div className="card list">
      <div className="row-item" style={{ display: 'block' }}>
        <div className="sub" style={{ marginBottom: 10 }}>
          Say the trigger on its own and CommaBird types the full text. Good for your address, email sign-off, links you share
          often.
        </div>
        {prefs.snippets.map((s) => (
          <div key={s.trigger} className="snippet">
            <div className="trigger">“{s.trigger}”</div>
            <div className="expansion">{s.text}</div>
            <button className="icon-btn" aria-label="Delete" title="Delete" onClick={() => remove(s)}>
              <Icon name="trash" />
            </button>
          </div>
        ))}
        <div style={{ display: 'grid', gridTemplateColumns: '180px 1fr auto', gap: 8, alignItems: 'start', marginTop: prefs.snippets.length ? 10 : 0 }}>
          <input className="input" placeholder="Say… (my address)" value={trigger} onChange={(e) => setTrigger(e.target.value)} />
          <textarea
            className="input"
            style={{ minHeight: 38, height: 38, padding: '9px 12px', resize: 'vertical', fontFamily: 'inherit' }}
            placeholder="…to type this"
            value={text}
            onChange={(e) => setText(e.target.value)}
          />
          <button className="btn ghost" style={{ height: 38 }} disabled={!trigger.trim() || !text.trim()} onClick={add}>
            Add
          </button>
        </div>
      </div>
    </div>
  );
}
