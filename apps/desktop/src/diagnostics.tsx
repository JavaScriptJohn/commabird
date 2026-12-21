import { useRef, useState } from 'react';
import { api, inTauri, type DiagnosticPreview } from './api';

const platforms = { windows: 'Windows', macos: 'macOS', linux: 'Linux' };

export function Diagnostics() {
  const dialog = useRef<HTMLDialogElement>(null);
  const [report, setReport] = useState<DiagnosticPreview['report'] | null>(null);
  const [reading, setReading] = useState(false);
  const [notice, setNotice] = useState('');

  async function review() {
    setReading(true);
    setNotice('');
    try {
      setReport((await api.reviewDiagnostics()).report);
    } catch {
      setReport(null);
    } finally {
      setReading(false);
    }
    if (dialog.current && !dialog.current.open) dialog.current.showModal();
  }

  async function copy() {
    if (!report?.events.length) return;
    try {
      const text = JSON.stringify(report, null, 2);
      if (inTauri) await api.copyText(text);
      else await navigator.clipboard.writeText(text);
      setNotice('Report copied.');
    } catch {
      setNotice('Couldn’t copy. Select the report and copy it manually.');
    }
  }

  return (
    <div className="card">
      <div className="row-item">
        <div className="grow">
          <div className="label">Local diagnostics</div>
          <div className="sub">Review this session’s dictation decisions. This build has no report upload.</div>
        </div>
        <button className="btn ghost" disabled={reading} onClick={review}>Review report</button>
      </div>
      <dialog className="diagnostics" ref={dialog} aria-labelledby="report-title" onClose={() => setReport(null)}>
        <h2 id="report-title">Review diagnostics</h2>
        {!report ? (
          <p role="alert">Couldn’t prepare the report. Please try again.</p>
        ) : !report.events.length ? (
          <p>No dictation activity yet. Try dictating, then come back to review this session’s report.</p>
        ) : (
          <>
            <p>{!inTauri && 'Sample data. '}Copy includes the version, platform and events below. It replaces your clipboard contents.</p>
            <div className="report-summary">
              <strong>CommaBird Source {report.version} · {platforms[report.platform]}</strong>
              <div>Last {report.events.length} {report.events.length === 1 ? 'event' : 'events'} this session, oldest first</div>
              <ol tabIndex={0} aria-label="Recent decisions">
                {report.events.map((event, index) => <li key={index}>{event}</li>)}
              </ol>
            </div>
          </>
        )}
        <div role="status">{notice}</div>
        <div className="report-actions">
          <button className="btn ghost" onClick={() => dialog.current?.close()}>Done</button>
          {!!report?.events.length && <button className="btn primary" onClick={copy}>Copy report</button>}
          {!report && <button className="btn primary" disabled={reading} onClick={review}>Review again</button>}
        </div>
      </dialog>
    </div>
  );
}
