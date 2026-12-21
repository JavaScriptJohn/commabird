import { Bird } from './brand';
import { useRef, useState, type ReactElement } from 'react';
import { api, type CallSource, type CallsAnswer } from './api';
import { Icon } from './components';

function clock(secs: number): string {
  const h = Math.floor(secs / 3600);
  const m = Math.floor((secs % 3600) / 60);
  const s = Math.floor(secs % 60);
  return h ? `${h}:${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}` : `${m}:${String(s).padStart(2, '0')}`;
}

/** Ask a question across everything you've said: calls, transcribed files
 * and dictations. The answer cites them; each source opens where it's from
 * (a call at that moment, a dictation in History). */
export function Ask({ onSource, placeholder }: { onSource: (s: CallSource) => void; placeholder?: string }) {
  const [question, setQuestion] = useState('');
  const [asking, setAsking] = useState(false);
  const [answer, setAnswer] = useState<CallsAnswer | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const asked = useRef(0);

  const ask = () => {
    const q = question.trim();
    if (!q || asking) return;
    const n = ++asked.current;
    setAsking(true);
    setProblem(null);
    api
      .callsAsk(q)
      .then((a) => n === asked.current && setAnswer(a))
      .catch((e) => {
        if (n !== asked.current) return;
        setAnswer(null);
        setProblem(String(e));
      })
      .finally(() => n === asked.current && setAsking(false));
  };

  const clear = () => {
    asked.current += 1;
    setAsking(false);
    setAnswer(null);
    setProblem(null);
    setQuestion('');
  };

  const byN = new Map((answer?.sources ?? []).map((s) => [s.n, s]));
  return (
    <div className={`card ask ${answer || asking || problem ? 'has-answer' : ''}`}>
      <form
        className="ask-row"
        onSubmit={(e) => {
          e.preventDefault();
          ask();
        }}
      >
        <Bird size={32} />
        <input
          value={question}
          placeholder={placeholder ?? 'Ask CommaBird about your calls and files…'}
          aria-label="Ask a question about your calls, files and dictations"
          onChange={(e) => setQuestion(e.target.value)}
          onKeyDown={(e) => e.key === 'Escape' && clear()}
        />
        {(answer || problem) && !asking && (
          <button type="button" className="tx-search-clear" aria-label="Clear the answer" onClick={clear}>
            <Icon name="x" size={13} />
          </button>
        )}
        <button className="btn gradient ask-go" disabled={!question.trim() || asking}>
          {asking ? 'Asking…' : 'Ask'}
        </button>
      </form>
      {asking && (
        <div className="ask-wait" role="status">
          <span className="ask-dots" aria-hidden>
            <i />
            <i />
            <i />
          </span>
          Reading what you’ve said…
        </div>
      )}
      {!asking && problem && <div className="ask-problem" role="alert">{problem}</div>}
      {!asking && answer && (
        <div className="ask-answer">
          <div className="ask-text">
            <Cited text={answer.text} sources={byN} onCite={onSource} />
          </div>
          {answer.sources.length > 0 && (
            <div className="ask-sources">
              {answer.sources.map((s) => (
                <button key={s.n} className="ask-source" onClick={() => onSource(s)}>
                  <span className="cite">{s.n}</span>
                  <span className="grow" style={{ minWidth: 0 }}>
                    <span className="ask-src-head">
                      {s.kind === 'dictation' && (
                        <span className="ask-kind" title="A dictation">
                          <Icon name="mic" size={12} />
                        </span>
                      )}
                      <b>{s.title}</b>
                      <span className="muted">
                        {' '}
                        · {s.when}
                        {s.summary ? ' · summary' : s.atMs !== null ? ` · ${clock(Math.floor(s.atMs / 1000))}` : ''}
                      </span>
                    </span>
                    <span className="ask-quote">“{s.quote}”</span>
                  </span>
                </button>
              ))}
            </div>
          )}
        </div>
      )}
    </div>
  );
}

/** An answer's text: short paragraphs and bullets, with each [n] a button
 * that shows its source. */
function Cited({
  text,
  sources,
  onCite,
}: {
  text: string;
  sources: Map<number, CallSource>;
  onCite: (s: CallSource) => void;
}) {
  const inline = (line: string, k: number) =>
    line.split(/(\[\d+\]|\*\*.+?\*\*)/g).map((part, i) => {
      const cite = part.match(/^\[(\d+)\]$/);
      if (cite) {
        const s = sources.get(Number(cite[1]));
        return s ? (
          <button key={`${k}-${i}`} className="cite" title={`${s.title} · ${s.when}`} onClick={() => onCite(s)}>
            {s.n}
          </button>
        ) : null;
      }
      const bold = part.match(/^\*\*(.+)\*\*$/);
      return bold ? <b key={`${k}-${i}`}>{bold[1]}</b> : part;
    });
  const out: ReactElement[] = [];
  let list: string[] = [];
  const flush = () => {
    if (list.length) out.push(<ul key={out.length}>{list.map((l, i) => <li key={i}>{inline(l, i)}</li>)}</ul>);
    list = [];
  };
  for (const raw of text.split('\n')) {
    const line = raw.trim();
    const item = line.match(/^(?:[-*•]|\d+[.)])\s+(.*)$/);
    if (item) {
      list.push(item[1]);
      continue;
    }
    flush();
    if (!line) continue;
    const h = line.match(/^#{1,4}\s+(.*)$/);
    out.push(<p key={out.length}>{inline(h ? h[1] : line, out.length)}</p>);
  }
  flush();
  return <>{out}</>;
}
