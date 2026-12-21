import { useEffect, useState } from 'react';
import { KEYLESS, PROVIDERS, STT_PROVIDERS, type ProviderId } from '@commabird/core';
import { api, inTauri, isMac, onLocalProgress, OS, type AppleAiStatus, type AppleSpeechStatus, type LocalModel } from './api';
import { Icon, KeyEditor } from './components';
import { freeOfflineModel, keylessVoice, useStore } from './store';

type Mode = 'free' | 'key';

/** Where the free, on-device engine stands, and what (if anything) the user can do about it. */
interface Free {
  ready: boolean;
  /** 0..1 while downloading. */
  progress: number | null;
  title: string;
  detail: string;
  action?: { label: string; run: () => void };
  /** A short line about polishing, shown under the engine. */
  polish: string;
}

/**
 * The free engine: Apple speech on a Mac that has it, an offline model
 * (Parakeet, or Whisper for other languages) everywhere else. Downloads
 * the speech model only after an explicit click.
 */
function useFreeEngine(active: boolean): Free {
  const { settings, update, toast } = useStore();
  const [speech, setSpeech] = useState<AppleSpeechStatus | null>(null);
  const [ai, setAi] = useState<AppleAiStatus | null>(null);
  const [models, setModels] = useState<LocalModel[] | null>(null);
  const [progress, setProgress] = useState<number | null>(null);
  const [preparing, setPreparing] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const useWhisper = !isMac || (speech !== null && speech !== 'ready' && speech !== 'needsDownload');
  const WHISPER = freeOfflineModel(settings.language);
  const engineName = WHISPER.startsWith('parakeet') ? 'Offline Parakeet' : 'Offline Whisper';
  const whisper = models?.find((m) => m.id === WHISPER);

  // On a Mac, ask whether Apple's engines are here. On a PC, go straight to Whisper.
  useEffect(() => {
    if (!isMac) return;
    api.appleSpeechStatus(settings.language).then(setSpeech).catch(() => setSpeech('unsupported'));
    const checkAi = () => api.appleAiStatus().then(setAi).catch(() => setAi('unavailable'));
    checkAi();
    window.addEventListener('focus', checkAi);
    return () => window.removeEventListener('focus', checkAi);
  }, []);

  useEffect(() => {
    if (!useWhisper) return;
    const refresh = () => api.localModels().then(setModels).catch(() => setModels([]));
    refresh();
    const un = onLocalProgress((p) => {
      if (p.id !== WHISPER) return;
      if (p.error) {
        setProgress(null);
        setError(p.error);
      } else if (p.finished) {
        setProgress(null);
        refresh();
      } else setProgress(p.total ? p.done / p.total : 0);
    });
    return () => {
      un.then((f) => f());
    };
  }, [useWhisper, WHISPER]);

  const download = () => {
    setError(null);
    setProgress(0);
    api.localDownload(WHISPER).catch((e) => {
      setProgress(null);
      setError(String(e));
    });
  };

  // Keep the settings pointing at the engine this computer can run.
  useEffect(() => {
    if (!active) return;
    if (useWhisper && (settings.sttProvider !== 'local' || settings.sttModel !== WHISPER)) update({ sttProvider: 'local', sttModel: WHISPER });
    if (isMac && ai && ai !== 'ready' && ai !== 'turnedOff' && ai !== 'downloading' && settings.cleanupEnabled && settings.cleanupProvider === 'apple')
      update({ cleanupEnabled: false });
  }, [active, useWhisper, ai, WHISPER]);

  const polish = !isMac
    ? 'Try basic dictation first. Choose optional cleanup under Voice & AI.'
    : ai === 'ready'
      ? 'Polished by Apple Intelligence, on this Mac.'
      : ai === 'turnedOff' || ai === 'downloading'
        ? 'Turn on Apple Intelligence in System Settings to have it polish your words.'
        : 'Try basic dictation first. Choose optional cleanup under Voice & AI.';

  if (isMac && !useWhisper) {
    if (speech === null) return { ready: false, progress: null, title: 'Apple speech', detail: 'Checking this Mac…', polish };
    if (speech === 'needsDownload')
      return {
        ready: false,
        progress: preparing ? 0.5 : null,
        title: 'Apple speech',
        detail: preparing ? 'macOS is downloading the speech model…' : 'macOS needs to download the speech model for your language once.',
        action: preparing
          ? undefined
          : {
              label: 'Download',
              run: async () => {
                setPreparing(true);
                const ok = await api.appleSpeechPrepare(settings.language).catch(() => false);
                setPreparing(false);
                if (!ok) toast('Couldn’t download the speech model. Check your connection and try again.');
                api.appleSpeechStatus(settings.language).then(setSpeech).catch(() => {});
              },
            },
        polish,
      };
    return { ready: true, progress: null, title: 'Apple speech', detail: 'Built into your Mac. Nothing to download.', polish };
  }

  const size = whisper ? `${Math.round(whisper.size / 1_000_000)} MB` : 'a few hundred MB';
  if (error) return { ready: false, progress: null, title: engineName, detail: error, action: { label: 'Try again', run: download }, polish };
  if (whisper?.downloaded) return { ready: true, progress: null, title: engineName, detail: 'Speech recognition runs on this computer.', polish };
  if (progress !== null || whisper?.downloading)
    return {
      ready: false,
      progress: progress ?? 0,
      title: engineName,
      detail: `Getting the voice model ready, ${Math.round((progress ?? 0) * 100)}% of ${size}. One time only.`,
      polish,
    };
  return {
    ready: false,
    progress: null,
    title: engineName,
    detail: inTauri ? `A one-time ${size} download from Hugging Face.` : `Simulate a ${size} download. No files are saved.`,
    action: { label: inTauri ? 'Download' : 'Simulate', run: download },
    polish,
  };
}

export function VoiceStep({ back, next }: { back: () => void; next: () => void }) {
  const { settings, update, keys } = useStore();
  const onDevice = settings.sttProvider === 'local' || settings.sttProvider === 'apple';
  const [mode, setMode] = useState<Mode>(onDevice ? 'free' : 'key');
  const free = useFreeEngine(mode === 'free');
  const keyReady = settings.sttProvider === 'custom' || !!keys[settings.sttProvider];
  const ready = mode === 'free' ? free.ready : !onDevice && keyReady;

  const chooseFree = () => {
    setMode('free');
    update(keylessVoice(settings.language));
  };
  const pick = (id: ProviderId) => {
    const p = PROVIDERS[id];
    const patch: Parameters<typeof update>[0] = { sttProvider: id, sttModel: p.sttModels[0].id };
    // Use the same provider for cleanup when it can, so one key is enough.
    if (p.cleanupModels.length) Object.assign(patch, { cleanupEnabled: true, cleanupProvider: id, cleanupModel: p.cleanupModels[0].id });
    update(patch);
  };
  const chooseKey = () => {
    setMode('key');
    if (onDevice) pick('groq');
  };

  return (
    <>
      <h1>Choose a speech engine</h1>
      <p className="lead">{inTauri ? 'You can change this later in Voice & AI.' : 'Explore the on-device option. Downloads and API keys are disabled in this demo.'}</p>

      <div className="engines">
        <div className={`engine ${mode === 'free' ? 'selected' : ''}`}>
          <button type="button" className="engine-head" aria-pressed={mode === 'free'} onClick={() => mode !== 'free' && chooseFree()}>
            <span className="engine-icon free">
              <Icon name="lock" />
            </span>
            <div className="grow">
              <div className="name">Free and private</div>
              <div className="desc">Your voice stays on this computer.</div>
            </div>
            <span className="tag good">Recommended</span>
          </button>
          {mode === 'free' && (
            <div className="engine-body">
              <div className="engine-row">
                <span className={`state ${free.ready ? 'done' : ''}`}>{free.ready ? <Icon name="check" /> : free.action ? <Icon name="arrow" /> : <span className="spin" />}</span>
                <div className="grow">
                  <div className="label">{free.title}</div>
                  <div className="sub">{free.detail}</div>
                  {free.progress !== null && (
                    <div className="progress">
                      <span style={{ width: `${Math.round(free.progress * 100)}%` }} />
                    </div>
                  )}
                </div>
                {free.action && (
                  <button className="btn ghost" onClick={free.action.run}>
                    {free.action.label}
                  </button>
                )}
              </div>
              <div className="engine-note">{free.polish}</div>
            </div>
          )}
        </div>

        {inTauri && <div className={`engine ${mode === 'key' ? 'selected' : ''}`}>
          <button type="button" className="engine-head" aria-pressed={mode === 'key'} onClick={() => mode !== 'key' && chooseKey()}>
            <span className="engine-icon key">
              <Icon name="key" />
            </span>
            <div className="grow">
              <div className="name">Your own AI key</div>
              <div className="desc">Your chosen provider receives dictation data and may charge for usage.</div>
            </div>
          </button>
          {mode === 'key' && (
            <div className="engine-body">
              <div className="choices" style={{ gridTemplateColumns: '1fr 1fr' }}>
                {STT_PROVIDERS.filter((p) => !KEYLESS.includes(p.id)).map((p) => (
                  <button
                    key={p.id}
                    type="button"
                    aria-pressed={settings.sttProvider === p.id}
                    className={`choice ${settings.sttProvider === p.id ? 'selected' : ''}`}
                    onClick={() => pick(p.id)}
                  >
                    <div className="name">
                      {settings.sttProvider === p.id ? <Icon name="check" size={16} /> : <span className="swatch" style={{ background: p.hue }} />}
                      {p.name}
                    </div>
                    <div className="desc">{p.tagline}</div>
                  </button>
                ))}
              </div>
              {!onDevice && (
                <div style={{ marginTop: 14 }}>
                  <KeyEditor id={settings.sttProvider} />
                </div>
              )}
            </div>
          )}
        </div>}
      </div>

      <div className="foot">
        <button className="btn ghost" onClick={back}>
          Back
        </button>
        <button className="btn primary big" disabled={!ready} onClick={next}>
          Continue <Icon name="arrow" />
        </button>
      </div>
    </>
  );
}
