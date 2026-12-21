import { useEffect, useRef, useState } from 'react';
import { api, inTauri } from './api';
import { Bird } from './brand';
import { Perch } from './perch';
import { Icon, open } from './components';

const SITE = 'https://commabird.com';
const SOURCE = 'https://github.com/JavaScriptJohn/commabird';
const TIPS = 'https://ko-fi.com/johnsz';
const DOWNLOADS = [
  { id: 'windows', label: 'Windows', sub: 'Windows 10 and 11', url: `${SITE}/download/windows` },
  { id: 'mac', label: 'Mac', sub: 'Apple silicon, macOS 12 or later', url: `${SITE}/download/mac` },
  { id: 'linux', label: 'Linux', sub: 'Ubuntu 24.04+ on X11 · x64 beta', url: `${SITE}/download/linux` },
];
const MESSAGE =
  "I’ve been using CommaBird to type by talking. Hold a key, say what you mean, and the words appear at your cursor. " +
  `It’s free and open source. Try it at ${SITE}`;

/** A button that copies `text` and says so for a moment. */
function CopyButton({ text, label = 'Copy', className = 'btn ghost' }: { text: string; label?: string; className?: string }) {
  const [done, setDone] = useState(false);
  const [failed, setFailed] = useState(false);
  const timer = useRef<number | undefined>(undefined);
  useEffect(() => () => window.clearTimeout(timer.current), []);
  return (
    <button
      className={className}
      onClick={() => {
        api
          .copyText(text)
          .then(() => {
            setFailed(false);
            setDone(true);
            window.clearTimeout(timer.current);
            timer.current = window.setTimeout(() => setDone(false), 1600);
          })
          .catch(() => setFailed(true));
      }}
    >
      <Icon name={done ? 'check' : 'copy'} size={16} />
      {done ? 'Copied' : failed ? 'Copy failed' : label}
    </button>
  );
}

export function Share() {
  const mail = `mailto:?subject=${encodeURIComponent('Type by talking with CommaBird')}&body=${encodeURIComponent(MESSAGE)}`;
  return (
    <div className="page">
      <p className="eyebrow">Tell a friend, or set up another computer</p>
      <h1 className="title">Share CommaBird</h1>

      <div className="card share-hero illustrated">
        <Perch />
        <div className="share-link">
          <span className="share-host">Send a download link</span>
          <span>commabird.com</span>
        </div>
        <div className="share-actions">
          <CopyButton text={SITE} label="Copy link" className="btn primary" />
          <button className="btn ghost" disabled={!inTauri} onClick={() => open(mail)}>
            <Icon name="mail" size={16} />
            Email it
          </button>
          <button className="btn ghost" disabled={!inTauri} onClick={() => open(SITE)}>
            <Icon name="external" size={16} />
            Open page
          </button>
        </div>
      </div>

      <h3 className="section-title">A message you can send</h3>
      <div className="card pad share-message">
        <p>{MESSAGE}</p>
        <CopyButton text={MESSAGE} label="Copy message" />
      </div>

      <h3 className="section-title">Direct downloads</h3>
      <div className="card list">
        {DOWNLOADS.map((d) => (
          <div className="row-item" key={d.id}>
            <div className="grow">
              <div className="label">{d.label}</div>
              <div className="sub">
                {d.sub} · <span className="share-url">{d.url.replace('https://', '')}</span>
              </div>
            </div>
            <CopyButton text={d.url} />
          </div>
        ))}
      </div>

      <h3 className="section-title">Feed the bird</h3>
      <div className="card pad share-bird">
        <Bird size={56} />
        <div className="share-message">
          <p>ChatGPT and Claude eat tokens. CommaBird works for seeds and takes tips in small bills.</p>
          <div className="share-support">
            {inTauri ? (
              <>
                <button className="btn primary" onClick={() => open(TIPS)}>
                  <Icon name="external" size={16} />
                  Tip on Ko-fi
                </button>
                <button className="btn ghost" onClick={() => open(SOURCE)}>
                  <Icon name="external" size={16} />
                  Star on GitHub
                </button>
              </>
            ) : (
              <CopyButton text={TIPS} label="Copy Ko-fi link" />
            )}
            <CopyButton text={SOURCE} label="Copy source link" />
          </div>
          <span className="share-note">Tips are optional. Every feature is free.</span>
        </div>
      </div>

      <h3 className="section-title">Getting started</h3>
      <div className="card list">
        <div className="row-item">
          <div className="grow">
            <div className="label">Start on this computer</div>
            <div className="sub">Choose Offline in Voice &amp; AI to get started without an API key.</div>
          </div>
        </div>
        <div className="row-item">
          <div className="grow">
            <div className="label">On Windows</div>
            <div className="sub">If SmartScreen appears, check the publisher. Cancel if you can’t verify who signed the installer.</div>
          </div>
        </div>
        <div className="row-item">
          <div className="grow">
            <div className="label">On a Mac</div>
            <div className="sub">
              Drag the app to Applications. If macOS can’t verify it, stop and check the download source. On first launch, allow Microphone and Accessibility.
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}
