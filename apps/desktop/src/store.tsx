import { Bird } from './brand';
import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import {
  DEFAULT_SETTINGS,
  PROVIDERS,
  requiredKeys,
  buildSystemPrompt,
  resolveNativeConfig,
  type CleanupStyle,
  type ProviderId,
  type UserSettings,
} from '@commabird/core';
import { api, DEFAULT_PREFS, isMac, onHistory, onKeysChanged, onLearnWord, onPhase, onSyncApplied, type DesktopConfig, type Dictation, type Phase, type Prefs } from './api';

interface Store {
  ready: boolean;
  chunkApis: string[];
  settings: UserSettings;
  prefs: Prefs;
  keys: Partial<Record<ProviderId, string>>;
  history: Dictation[];
  mics: string[];
  defaultMic: string | null;
  version: string;
  onboarded: boolean;
  phase: Phase;
  phaseMessage: string | null;
  hotkeyError: string | null;
  missingKeys: ProviderId[];
  update: (patch: Partial<UserSettings>) => void;
  updatePrefs: (patch: Partial<Prefs>) => Promise<string | null>;
  saveKey: (id: ProviderId, key: string) => Promise<void>;
  deleteKey: (id: ProviderId) => Promise<void>;
  finishOnboarding: () => void;
  removeHistory: (id: string) => void;
  editHistory: (id: string, text: string) => void;
  /** Puts an entry the app changed (Try again) in place of the old one. */
  replaceHistory: (entry: Dictation) => void;
  clearHistory: () => void;
  refreshMics: () => void;
  toast: (msg: string) => void;
}

const Ctx = createContext<Store | null>(null);

export function useStore(): Store {
  const s = useContext(Ctx);
  if (!s) throw new Error('StoreProvider missing');
  return s;
}

const STYLES: CleanupStyle[] = ['natural', 'polished', 'casual', 'verbatim'];

/** The shared config plus a cleanup prompt per style, so Rust can match the app. */
function desktopConfig(s: UserSettings): DesktopConfig {
  const stylePrompts = Object.fromEntries(STYLES.map((st) => [st, buildSystemPrompt(st, s.dictionary)])) as Record<CleanupStyle, string>;
  return { ...resolveNativeConfig(s), stylePrompts, defaultStyle: s.style, cleanupAllowed: s.cleanupEnabled };
}

/** Fill in fields added after the user's settings were saved. */
function withDefaults(saved: Partial<UserSettings> | null): UserSettings {
  const s = { ...DEFAULT_SETTINGS, ...(saved ?? {}) } as UserSettings;
  if (!PROVIDERS[s.sttProvider]?.sttModels.length) s.sttProvider = DEFAULT_SETTINGS.sttProvider;
  if (!PROVIDERS[s.cleanupProvider]?.cleanupModels.length) s.cleanupProvider = DEFAULT_SETTINGS.cleanupProvider;
  // Apple speech and Apple Intelligence are Mac only; a PC can get them from synced settings.
  if (s.sttProvider === 'apple' && !isMac) Object.assign(s, { sttProvider: DEFAULT_SETTINGS.sttProvider, sttModel: DEFAULT_SETTINGS.sttModel });
  if (s.cleanupProvider === 'apple' && !isMac) Object.assign(s, { cleanupEnabled: false, cleanupProvider: DEFAULT_SETTINGS.cleanupProvider, cleanupModel: DEFAULT_SETTINGS.cleanupModel });
  // Offline cleanup (llama.cpp) is Windows and Linux only; a Mac can get it from synced settings.
  if (s.cleanupProvider === 'local' && isMac) Object.assign(s, { cleanupEnabled: false, cleanupProvider: DEFAULT_SETTINGS.cleanupProvider, cleanupModel: DEFAULT_SETTINGS.cleanupModel });
  // A model that doesn't belong to the provider (left over from a synced Mac-only choice) would 404.
  if (!PROVIDERS[s.sttProvider].sttModels.some((m) => m.id === s.sttModel)) s.sttModel = PROVIDERS[s.sttProvider].sttModels[0].id;
  if (!PROVIDERS[s.cleanupProvider].cleanupModels.some((m) => m.id === s.cleanupModel)) s.cleanupModel = PROVIDERS[s.cleanupProvider].cleanupModels[0].id;
  return s;
}

/**
 * What a fresh install starts with: speech to text on this computer, so
 * CommaBird works before anyone has an API key. A key is the upgrade.
 */
export function keylessVoice(language = 'auto'): Partial<UserSettings> {
  return isMac
    ? { sttProvider: 'apple', sttModel: 'on-device', cleanupEnabled: true, cleanupProvider: 'apple', cleanupModel: 'on-device' }
    : { sttProvider: 'local', sttModel: freeOfflineModel(language), cleanupEnabled: false };
}

/** Languages Parakeet v3 knows (it tells them apart on its own). */
const PARAKEET_V3 = 'bg hr cs da nl en et fi fr de el hu it lv lt mt pl pt ro sk sl es sv ru uk'.split(' ');

/**
 * The offline model for the free engine: Parakeet, which is faster and more
 * accurate than Whisper on an ordinary CPU; Whisper for languages Parakeet
 * doesn't know.
 */
export function freeOfflineModel(language: string): string {
  const lang = (language || 'auto').toLowerCase().split(/[-_]/)[0];
  if (lang === 'auto' || lang === 'en') return 'parakeet-en';
  return PARAKEET_V3.includes(lang) ? 'parakeet-v3' : 'large-v3-turbo';
}

/**
 * The offline speech models Transcribe can use for a language, best first
 * (see local::transcribe_model): Parakeet, as Yogurt does, then Whisper.
 * The first is the one to offer for download.
 */
export function transcribeModels(language: string): string[] {
  const lang = (language || 'auto').toLowerCase().split(/[-_]/)[0];
  if (lang === 'auto' || lang === 'en') return ['parakeet-en', 'parakeet-v3', 'large-v3-turbo', 'small.en', 'base.en'];
  return PARAKEET_V3.includes(lang) ? ['parakeet-v3', 'large-v3-turbo'] : ['large-v3-turbo'];
}

export function StoreProvider({ children }: { children: ReactNode }) {
  const [ready, setReady] = useState(false);
  const [chunkApis, setChunkApis] = useState<string[]>([]);
  const [settings, setSettings] = useState<UserSettings>(DEFAULT_SETTINGS);
  const [prefs, setPrefs] = useState<Prefs>(DEFAULT_PREFS);
  const [keys, setKeys] = useState<Partial<Record<ProviderId, string>>>({});
  const [history, setHistory] = useState<Dictation[]>([]);
  const [mics, setMics] = useState<string[]>([]);
  const [defaultMic, setDefaultMic] = useState<string | null>(null);
  const [version, setVersion] = useState('');
  const [onboarded, setOnboarded] = useState(true);
  const [phase, setPhase] = useState<Phase>('idle');
  const [phaseMessage, setPhaseMessage] = useState<string | null>(null);
  const [hotkeyError, setHotkeyError] = useState<string | null>(null);
  const [toastMsg, setToastMsg] = useState<string | null>(null);
  const toastTimer = useRef<number>(0);
  const saveTimer = useRef<number>(0);
  const latest = useRef({ settings, prefs });
  latest.current = { settings, prefs };

  useEffect(() => {
    api.bootstrap().then((b) => {
      const s = withDefaults(b.settings ?? (b.onboarded ? null : keylessVoice()));
      setSettings(s);
      setChunkApis(b.chunkApis);
      setPrefs({ ...DEFAULT_PREFS, ...b.prefs });
      setKeys(b.keys);
      setHistory(b.history);
      setMics(b.mics);
      setDefaultMic(b.defaultMic);
      setVersion(b.version);
      setOnboarded(b.onboarded);
      setHotkeyError(b.hotkeyError);
      setReady(true);
      // Re-send the resolved config on every launch, so fields added in an
      // update (like per-app style prompts) reach the native side.
      api.saveSettings(s, desktopConfig(s), { ...DEFAULT_PREFS, ...b.prefs }).catch(() => {});
    });
    const un1 = onPhase((e) => {
      setPhase(e.phase);
      setPhaseMessage(e.message);
    });
    const un2 = onHistory((e) => setHistory((h) => [e, ...h].slice(0, 500)));
    // Another computer changed words, snippets or styles: take them, and
    // rebuild the prompts that depend on the dictionary.
    const un3 = onSyncApplied((e) => {
      const s = withDefaults(e.settings);
      const p = { ...DEFAULT_PREFS, ...e.prefs };
      setSettings(s);
      setPrefs(p);
      api.saveSettings(s, desktopConfig(s), p).catch(() => {});
    });
    // API keys came in from the account.
    const un4 = onKeysChanged(setKeys);
    return () => {
      un1.then((f) => f());
      un2.then((f) => f());
      un3.then((f) => f());
      un4.then((f) => f());
    };
  }, []);

  const persist = useCallback((s: UserSettings, p: Prefs) => api.saveSettings(s, desktopConfig(s), p), []);

  const update = useCallback(
    (patch: Partial<UserSettings>) => {
      setSettings((prev) => {
        const next = { ...prev, ...patch };
        window.clearTimeout(saveTimer.current);
        saveTimer.current = window.setTimeout(() => persist(next, latest.current.prefs).catch(() => {}), 250);
        return next;
      });
    },
    [persist],
  );

  // A spelling the user fixed by hand, added from the pill.
  useEffect(() => {
    const un = onLearnWord((word) => {
      const words = latest.current.settings.dictionary;
      if (!words.some((w) => w.toLowerCase() === word.toLowerCase())) update({ dictionary: [...words, word] });
    });
    return () => {
      un.then((f) => f());
    };
  }, [update]);

  const updatePrefs = useCallback(
    async (patch: Partial<Prefs>) => {
      const next = { ...latest.current.prefs, ...patch };
      try {
        await persist(latest.current.settings, next);
        setPrefs(next);
        setHotkeyError(null);
        return null;
      } catch (e) {
        const msg = String(e);
        if (patch.hotkey) setHotkeyError(msg);
        return msg;
      }
    },
    [persist],
  );

  const refreshMics = useCallback(() => {
    api
      .listMics()
      .then((m) => {
        setMics(m.devices);
        setDefaultMic(m.default);
      })
      .catch(() => {});
  }, []);

  const toast = useCallback((msg: string) => {
    setToastMsg(msg);
    window.clearTimeout(toastTimer.current);
    toastTimer.current = window.setTimeout(() => setToastMsg(null), 1800);
  }, []);

  const value = useMemo<Store>(
    () => ({
      ready,
      chunkApis,
      settings,
      prefs,
      keys,
      history,
      mics,
      defaultMic,
      version,
      onboarded,
      phase,
      phaseMessage,
      hotkeyError,
      missingKeys: requiredKeys(settings).filter((id) => !keys[id]),
      update,
      updatePrefs,
      saveKey: async (id, key) => {
        const masked = await api.saveKey(id, key);
        setKeys((k) => ({ ...k, [id]: masked }));
      },
      deleteKey: async (id) => {
        await api.deleteKey(id);
        setKeys((k) => {
          const n = { ...k };
          delete n[id];
          return n;
        });
      },
      finishOnboarding: () => {
        setOnboarded(true);
        api.setOnboarded(true).catch(() => {});
      },
      removeHistory: (id) => {
        setHistory((h) => h.filter((e) => e.id !== id));
        api.historyDelete(id).catch(() => {});
      },
      editHistory: (id, text) => {
        setHistory((h) => h.map((e) => (e.id === id ? { ...e, text, words: text.split(/\s+/).filter(Boolean).length } : e)));
        api.historyUpdate(id, text).catch(() => {});
      },
      replaceHistory: (entry) => {
        setHistory((h) => h.map((e) => (e.id === entry.id ? entry : e)));
      },
      clearHistory: () => {
        setHistory([]);
        api.historyClear().catch(() => {});
      },
      refreshMics,
      toast,
    }),
    [ready, chunkApis, settings, prefs, keys, history, mics, defaultMic, version, onboarded, phase, phaseMessage, hotkeyError, update, updatePrefs, refreshMics, toast],
  );

  return (
    <Ctx.Provider value={value}>
      {children}
      {toastMsg && <div className="toast" role="status"><Bird size={26} />{toastMsg}</div>}
    </Ctx.Provider>
  );
}
