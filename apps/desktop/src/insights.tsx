import { useState } from 'react';
import { minutesSaved } from '@commabird/core';
import type { Dictation } from './api';
import { Bird } from './brand';

function dayStart(ts: number, offset = 0): number {
  const d = new Date(ts);
  d.setDate(d.getDate() + offset);
  d.setHours(0, 0, 0, 0);
  return d.getTime();
}

function hours(mins: number): string {
  if (mins < 60) return `${Math.round(mins)}m`;
  const h = Math.floor(mins / 60);
  const m = Math.round(mins % 60);
  return m ? `${h}h ${m}m` : `${h}h`;
}

/** Words per day, streak, speaking pace and top apps, from local history. */
export function Insights({ history }: { history: Dictation[] }) {
  const [selected, setSelected] = useState(13);
  const [hover, setHover] = useState<number | null>(null);
  const ok = history.filter((e) => !e.error && e.words > 0);
  if (ok.length < 3) {
    return (
      <div className="card empty stats-empty">
        <Bird size={76} />
        <h3>See how your voice adds up</h3>
        The two-week chart appears after three dictations.
      </div>
    );
  }

  const today = dayStart(Date.now());
  const days = Array.from({ length: 14 }, (_, i) => {
    // The days on either side of a clock change can be 23 or 25 hours long.
    const start = dayStart(today, i - 13);
    const end = dayStart(start, 1);
    const words = ok.filter((e) => e.createdAt >= start && e.createdAt < end).reduce((n, e) => n + e.words, 0);
    return { start, words };
  });
  const max = Math.max(...days.map((d) => d.words), 1);

  const byDay = new Set(ok.map((e) => dayStart(e.createdAt)));
  let streak = 0;
  for (let d = byDay.has(today) ? today : dayStart(today, -1); byDay.has(d); d = dayStart(d, -1)) streak++;

  const total = ok.reduce((n, e) => n + e.words, 0);
  const speaking = ok.filter((e) => e.durationMs > 2000 && !e.command);
  const pace = speaking.length
    ? Math.round(speaking.reduce((n, e) => n + e.words, 0) / (speaking.reduce((n, e) => n + e.durationMs, 0) / 60000))
    : null;

  const apps = new Map<string, number>();
  for (const e of ok) if (e.app) apps.set(e.app, (apps.get(e.app) ?? 0) + e.words);
  const top = [...apps.entries()].sort((a, b) => b[1] - a[1]).slice(0, 5);
  const topMax = top[0]?.[1] ?? 1;

  const fmtDay = (ts: number) => new Date(ts).toLocaleDateString(undefined, { weekday: 'short', month: 'short', day: 'numeric' });
  const shown = hover ?? selected;

  return (
    <>
      <h3 className="section-title">Your last two weeks</h3>
      <div className="insights">
        <div className="card pad chart-card">
          <div className="chart-head">
            <div>
              <div className="chart-v">{days[shown].words.toLocaleString()} words</div>
              <div className="sub muted">{shown === 13 ? 'Today' : fmtDay(days[shown].start)}</div>
            </div>
            <Bird size={52} />
          </div>
          <div className="bars14" onMouseLeave={() => setHover(null)} role="group" aria-label="Words dictated per day, last 14 days">
            {days.map((d, i) => (
              <button
                key={d.start}
                className={`col ${shown === i ? 'on' : ''}`}
                aria-label={`${fmtDay(d.start)}, ${d.words.toLocaleString()} words`}
                aria-pressed={selected === i}
                tabIndex={i === selected ? 0 : -1}
                onMouseEnter={() => setHover(i)}
                onFocus={() => setHover(null)}
                onClick={() => setSelected(i)}
                onKeyDown={(event) => {
                  const next = event.key === 'ArrowLeft' ? Math.max(0, i - 1)
                    : event.key === 'ArrowRight' ? Math.min(13, i + 1)
                    : event.key === 'Home' ? 0 : event.key === 'End' ? 13 : null;
                  if (next === null) return;
                  event.preventDefault();
                  setHover(null);
                  setSelected(next);
                  const button = event.currentTarget.parentElement?.children[next];
                  if (button instanceof HTMLButtonElement) button.focus();
                }}
              >
                <span className="bar" style={{ height: `${d.words ? Math.max(3, (d.words / max) * 100) : 0}%` }} />
                <span className="base" />
              </button>
            ))}
          </div>
          <div className="axis">
            <span>{fmtDay(days[0].start).replace(/^\w+,?\s/, '')}</span>
            <span>Today</span>
          </div>
        </div>

        <div className="mini-stats">
          <div className="card stat">
            <div className="v">{streak}</div>
            <div className="k">{streak === 1 ? 'Day in a row' : 'Days in a row'}</div>
          </div>
          <div className="card stat">
            <div className="v">{pace ?? '–'}</div>
            <div className="k">Words a minute when you talk</div>
          </div>
          <div className="card stat">
            <div className="v">{hours(minutesSaved(total))}</div>
            <div className="k">Saved across {total.toLocaleString()} words</div>
          </div>
        </div>
      </div>

      {top.length > 0 && (
        <div className="card pad" style={{ marginTop: 12 }}>
          <div className="label" style={{ fontWeight: 600, marginBottom: 10 }}>
            Where you talk most
          </div>
          {top.map(([name, words]) => (
            <div key={name} className="app-bar">
              <span className="name">{name}</span>
              <span className="track">
                <span style={{ width: `${Math.max(2, (words / topMax) * 100)}%` }} />
              </span>
              <span className="n">{words.toLocaleString()}</span>
            </div>
          ))}
        </div>
      )}
    </>
  );
}
