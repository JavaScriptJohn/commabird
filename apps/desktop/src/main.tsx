import { useEffect, useState } from 'react';
import { createRoot } from 'react-dom/client';
import '@fontsource-variable/inter';
import '@fontsource/instrument-serif/400.css';
import '@fontsource/instrument-serif/400-italic.css';
import './styles.css';
import { ExamplePill, Wordmark } from './brand';
import { Perch } from './perch';
import { api, isLinux, isMac, inTauri, onNav, singleKeyName, type AccountStatus, type CallSource } from './api';
import { GoogleMark, Icon, Keys, MicPicker, useVoiceState } from './components';
import { HotkeyStep, KeyStage, PracticeStep } from './firstrun';
import { History, Home, Models, Settings } from './screens';
import { Share } from './share';
import { StoreProvider, useStore } from './store';
import { Transcribe } from './transcribe';
import { VoiceStep } from './voicestep';

const NAV = [
  { id: 'home', label: 'Home', icon: 'home' },
  { id: 'history', label: 'History', icon: 'history' },
  { id: 'transcribe', label: 'Transcribe', icon: 'file' },
  { id: 'models', label: 'Voice & AI', icon: 'sparkle' },
  { id: 'settings', label: 'Settings', icon: 'sliders' },
  { id: 'share', label: 'Share', icon: 'share' },
];

function initialPage(): string {
  const m = location.hash.slice(1);
  return NAV.some((n) => n.id === m) ? m : 'home';
}

function Shell() {
  const { prefs } = useStore();
  const [page, setPage] = useState(initialPage);
  // A transcript another window asked to see (a new object each time).
  const [openTranscript, setOpenTranscript] = useState<{ id: string; source?: CallSource } | null>(null);
  // A dictation an answer cited (a new key each time).
  const [openDictation, setOpenDictation] = useState<{ id: string; key: number } | null>(null);
  useOwnWindowHotkey(prefs.hotkey);
  useEffect(() => {
    const off = onNav((n) => {
      if (!NAV.some((x) => x.id === n.page)) return;
      setPage(n.page);
      if (n.open) setOpenTranscript({ id: n.open });
    });
    return () => {
      off.then((f) => f());
    };
  }, []);
  const status = useVoiceState();

  return (
    <div className="shell">
      <nav className="sidebar" aria-label="CommaBird">
        <Wordmark />
        {NAV.map((n) => (
          <button
            key={n.id}
            aria-current={page === n.id ? 'page' : undefined}
            className={`nav ${page === n.id ? 'active' : ''}`}
            onClick={() => {
              setPage(n.id);
              setOpenTranscript(null);
              setOpenDictation(null);
            }}
          >
            <Icon name={n.icon} size={20} />
            {n.label}
          </button>
        ))}
        <div className="spacer" />
        <div className="status-chip">
          <span className="availability" role="status">
            <span className={`dot ${status.cls}`} />
            {status.cls === 'ready' ? (inTauri ? 'Ready' : 'Offline demo') : status.text}
          </span>
          <Keys accel={prefs.hotkey} />
        </div>
      </nav>
      <main key={page} className="main">
        {page === 'home' && <Home key="home" go={setPage} />}
        {page === 'history' && (
          <History
            key="history"
            focus={openDictation}
            onCall={(s) => {
              setOpenTranscript({ id: s.id, source: s });
              setPage('transcribe');
            }}
          />
        )}
        {page === 'transcribe' && (
          <Transcribe
            key="transcribe"
            open={openTranscript}
            onDictation={(s) => {
              setOpenDictation({ id: s.id, key: Date.now() });
              setPage('history');
            }}
          />
        )}
        {page === 'models' && <Models key="models" />}
        {page === 'settings' && <Settings key="settings" go={setPage} />}
        {page === 'share' && <Share key="share" />}
      </main>
    </div>
  );
}

/** Windows can keep CommaBird's keyboard hook from seeing keys typed into
 * CommaBird's own window, so the window passes its single-key hotkey on itself.
 * CommaBird ignores the copy when the hook saw the same press. (On Linux the
 * X server shows CommaBird every key, its own window's too.) */
function useOwnWindowHotkey(hotkey: string) {
  useEffect(() => {
    if (isMac || isLinux || hotkey.includes('+')) return;
    const on = (down: boolean) => (e: KeyboardEvent) => {
      if (singleKeyName(e.code) !== hotkey) return;
      // A lone Alt would otherwise move focus to the window's menu.
      if (e.key === 'Alt') e.preventDefault();
      if (!e.repeat) api.windowKey(e.code, down).catch(() => {});
    };
    const onDown = on(true);
    const onUp = on(false);
    window.addEventListener('keydown', onDown, true);
    window.addEventListener('keyup', onUp, true);
    return () => {
      window.removeEventListener('keydown', onDown, true);
      window.removeEventListener('keyup', onUp, true);
    };
  }, [hotkey]);
}

// ---- first run ----------------------------------------------------------------

function Onboarding() {
  const { prefs, finishOnboarding, toast } = useStore();
  useOwnWindowHotkey(prefs.hotkey);
  const [step, setStep] = useState(0);
  const [practiceDemo, setPracticeDemo] = useState(true);
  const [said, setSaid] = useState('');
  const [account, setAccount] = useState<AccountStatus | null>(null);
  const [signingIn, setSigningIn] = useState(false);
  useEffect(() => {
    api.accountStatus().then(setAccount).catch(() => {});
  }, []);

  const begin = () => {
    api.prepareVoiceDetector().catch(() => toast('Voice detection setup failed. Restart to retry.'));
    setStep(1);
  };
  // Only configured builds can sign in and retrieve settings before setup.
  const signIn = async () => {
    setSigningIn(true);
    try {
      const s = await api.accountSignIn();
      setAccount(s);
      toast(`Signed in as ${s.email}`);
      begin();
    } catch (e) {
      if (!/cancel/i.test(String(e))) toast(String(e));
    } finally {
      setSigningIn(false);
    }
  };
  const steps = [
    <>
      <h1 className="welcome">
        Talk anywhere. <em>Type nothing.</em>
      </h1>
      <p className="lead">
        {inTauri ? 'This build has its own settings and history. Get started downloads a 1.2 MB voice detector from Hugging Face.' :
          'Try the setup with sample data. This browser demo uses simulated speech and leaves your microphone off.'}
      </p>
      <div className="foot">
        <button className="btn primary big" onClick={begin}>
          Get started <Icon name="arrow" />
        </button>
        {account?.configured && !account.email && (
          <div className="onb-account">
            {signingIn ? (
              <>
                <span>Finish signing in in your browser.</span>
                <button className="btn quiet" onClick={() => api.accountCancelSignIn().catch(() => {})}>
                  Cancel
                </button>
              </>
            ) : (
              <>
                <span>Already use CommaBird?</span>
                <button className="btn quiet google" onClick={signIn}>
                  <GoogleMark />
                  Sign in with Google
                </button>
              </>
            )}
          </div>
        )}
      </div>
    </>,
    <>
      <h1>Which microphone?</h1>
      <p className="lead">{inTauri ? 'Pick your microphone and say a few words to check the levels.' : 'These microphone choices and levels are examples. The demo never records audio.'}</p>
      <MicPicker />
      <div className="foot">
        <button className="btn ghost" onClick={() => setStep(0)}>
          Back
        </button>
        <button className="btn primary big" onClick={() => setStep(2)}>
          Continue <Icon name="arrow" />
        </button>
      </div>
    </>,
    <VoiceStep key="voice" back={() => setStep(1)} next={() => setStep(3)} />,
    <HotkeyStep key="hotkey" back={() => setStep(2)} next={() => setStep(4)} />,
    <PracticeStep
      key="practice"
      back={() => setStep(3)}
      finish={finishOnboarding}
      onState={(t, words) => {
        setPracticeDemo(t === 'ready' || t === 'empty' || t === 'cancelled' || t === 'error');
        setSaid(words);
      }}
    />,
  ];

  return (
    <div className="onb">
      <div key={step} className="left">
        <div className="setup-heading">
          <Wordmark />
          <span>Step {step + 1} of {steps.length}</span>
        </div>
        <div className="steps" aria-hidden="true">
          {steps.map((_, i) => (
            <span key={i} className={i <= step ? 'on' : ''} />
          ))}
        </div>
        <div className="setup-step">
          {steps[step]}
        </div>
      </div>
      <div className={`right illustrated${step >= 3 ? ' practice-art' : ''}`}>
        <Perch />
        {step >= 3 ? (
          <KeyStage hotkey={prefs.hotkey} demo={step === 4 && practiceDemo} said={step === 4 ? said : ''} />
        ) : (
          <div className="setup-preview">
            <ExamplePill />
            <div className="setup-paper">
              <span>“Let’s meet at three, no, four.”</span>
              <Icon name="arrow" />
              <strong>Let’s meet at 4.</strong>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}

function App() {
  const { ready, onboarded } = useStore();
  if (!ready) return null;
  return (
    <>
      {/* Mac: the page runs up under the title bar (it follows light and
          dark with the page), so this strip stands in for it as the place
          to drag the window from. */}
      {isMac && <div className="titlebar" data-tauri-drag-region />}
      {onboarded ? <Shell /> : <Onboarding />}
    </>
  );
}

if (isMac) document.documentElement.classList.add('mac');

createRoot(document.getElementById('root')!).render(
  <StoreProvider>
    <App />
  </StoreProvider>,
);
