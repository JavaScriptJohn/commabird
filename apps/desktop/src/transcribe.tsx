import { Bird, Voiceprint } from './brand';
import { useEffect, useMemo, useReducer, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type ReactElement, type ReactNode } from 'react';
import { open as openDialog, save as saveDialog } from '@tauri-apps/plugin-dialog';
import { getCurrentWebview } from '@tauri-apps/api/webview';
import {
  api,
  inTauri,
  onFilesProgress,
  onMeetingFailed,
  onMeetingFinished,
  onMeetingLive,
  onMeetingNote,
  onMeetingNotes,
  onMeetingNotesFailed,
  onMeetingStarted,
  onMeetingStopping,
  onMeetingTick,
  onTranscriptChanged,
  type CallLine,
  type CallSource,
  type FilesProgress,
  type Transcript,
} from './api';
import { Ask } from './ask';
import { CallPlayer } from './callplayer';
import { Icon, scrollBehavior } from './components';
import { useStore } from './store';

const MEDIA = ['mp3', 'm4a', 'wav', 'flac', 'ogg', 'opus', 'aac', 'mp4', 'mov', 'm4v', 'webm', 'mkv'];

function clock(secs: number): string {
  const h = Math.floor(secs / 3600);
  const m = Math.floor((secs % 3600) / 60);
  const s = Math.floor(secs % 60);
  return h ? `${h}:${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}` : `${m}:${String(s).padStart(2, '0')}`;
}

function fileName(path: string): string {
  return path.split(/[\\/]/).pop() ?? path;
}

function stageText(p: FilesProgress | undefined): string {
  if (!p || p.stage === 'reading') return 'Reading the audio…';
  if (p.stage === 'waiting') return 'The provider asked us to slow down. Retrying…';
  if (p.stage === 'done') return 'Finishing…';
  return p.total > 1 ? `Transcribing part ${Math.min(p.done + 1, p.total)} of ${p.total}…` : 'Transcribing…';
}

/** What's left once a call stops: the turns of its last few seconds. */
function finishingText(p: FilesProgress | undefined): string {
  if (!p || p.stage === 'done' || p.total <= 1) return 'Transcribing…';
  return `Transcribing ${Math.min(p.done + 1, p.total)} of ${p.total}…`;
}

interface Job {
  key: string;
  name: string;
  progress?: FilesProgress;
}

/** `open` asks for a transcript to be shown open (the call card's Open). */
export function Transcribe({
  open,
  onDictation,
}: {
  /** A transcript to show (a new object each time), at a source if given. */
  open?: { id: string; source?: CallSource } | null;
  /** An answer cited a dictation: show it in History. */
  onDictation?: (s: CallSource) => void;
}) {
  const { toast, missingKeys, history } = useStore();
  const [items, setItems] = useState<Transcript[]>([]);
  const [jobs, setJobs] = useState<Job[]>([]);
  const [openId, setOpenId] = useState<string | null>(null);
  const [recording, setRecording] = useState(false);
  const [secs, setSecs] = useState(0);
  const [level, setLevel] = useState(0);
  const [themLevel, setThemLevel] = useState<number | null>(null);
  const [hearsComputer, setHearsComputer] = useState(true);
  const [dragging, setDragging] = useState(false);
  // The call's lines so far, from the start of a recording until its
  // transcript is ready (null when no call is being recorded).
  const [live, setLive] = useState<CallLine[] | null>(null);
  const [liveProblem, setLiveProblem] = useState<string | null>(null);
  const [speaking, setSpeaking] = useState<'me' | 'them' | null>(null);
  // Calls whose summary is being written.
  const [noting, setNoting] = useState<Set<string>>(new Set());
  const [query, setQuery] = useState('');
  // A source of an answer to show: its transcript opens at that moment.
  const [focus, setFocus] = useState<Focus | null>(null);
  const busyRef = useRef(new Set<string>());
  // The call's length and sides, for its progress row once it stops.
  const call = useRef({ secs: 0, twoSided: false, hears: true });
  // Whether the other side made any sound during this call, to say so when
  // the computer's sound stayed silent (the call played somewhere CommaBird
  // couldn't hear).
  const them = useRef({ ticks: 0, heard: false });

  useEffect(() => {
    api.transcriptsList().then(setItems).catch(() => {});
    api
      .meetingActive()
      .then((on) => {
        setRecording(on);
        if (on) api.meetingLive().then((l) => l && setLive(l.lines)).catch(() => {});
      })
      .catch(() => {});
    api
      .meetingHearsComputer()
      .then((h) => {
        setHearsComputer(h);
        call.current.hears = h;
      })
      .catch(() => {});
    const un1 = onFilesProgress((p) => setJobs((js) => js.map((j) => (j.key === p.job ? { ...j, progress: p } : j))));
    const un2 = onMeetingTick((t) => {
      setLevel(t.me);
      setThemLevel(t.them);
      setSecs(t.secs);
      call.current.secs = t.secs;
      setSpeaking(t.me > SPEAKING && t.me >= (t.them ?? 0) ? 'me' : (t.them ?? 0) > SPEAKING ? 'them' : null);
      if (t.them !== null) {
        them.current.ticks += 1;
        if (t.them > 0.0005) them.current.heard = true;
      }
    });
    const un4 = onMeetingLive((l) => {
      setLive(l.lines);
      setLiveProblem(l.problem);
    });
    const un5 = onMeetingNote((n) => toast(n));
    // A call starts and stops from here, from the call card, or by itself
    // when the call ends, so the page follows the events.
    const un6 = onMeetingStarted((started) => {
      setSecs(0);
      setLevel(0);
      setThemLevel(started.them ? 0 : null);
      call.current = { ...call.current, secs: 0, twoSided: started.them };
      them.current = { ticks: 0, heard: false };
      setLive([]);
      setLiveProblem(null);
      setSpeaking(null);
      setRecording(true);
      if (started.note && call.current.hears) toast(`Recording your mic only. ${started.note}`);
    });
    const un7 = onMeetingStopping(() => {
      setRecording(false);
      setSpeaking(null);
      setLive((l) => l ?? []);
      const name = `${call.current.twoSided ? 'Call' : 'Meeting'}, ${clock(call.current.secs)}`;
      setJobs((js) => [...js.filter((j) => j.key !== 'meeting'), { key: 'meeting', name }]);
      if (them.current.ticks >= 20 && !them.current.heard) {
        toast("CommaBird didn't hear any sound from this computer during the call, so only your side will be in the transcript.");
      }
    });
    const callDone = () => {
      setJobs((js) => js.filter((j) => j.key !== 'meeting'));
      setLive(null);
    };
    const un8 = onMeetingFinished((t) => {
      callDone();
      added(t);
    });
    const un9 = onMeetingFailed((why) => {
      callDone();
      toast(why);
    });
    const notingOff = (id: string) =>
      setNoting((n) => {
        const next = new Set(n);
        next.delete(id);
        return next;
      });
    const un10 = onMeetingNotes((id) => setNoting((n) => new Set(n).add(id)));
    const un11 = onMeetingNotesFailed((id, why) => {
      notingOff(id);
      toast(`Couldn’t summarize the call: ${why}`);
    });
    const un12 = onTranscriptChanged((t) => {
      notingOff(t.id);
      setItems((xs) => xs.map((x) => (x.id === t.id ? t : x)));
    });

    let un3: Promise<() => void> = Promise.resolve(() => {});
    if (inTauri) {
      un3 = getCurrentWebview().onDragDropEvent((e) => {
        const t = e.payload.type;
        if (t === 'enter' || t === 'over') setDragging(true);
        else if (t === 'leave') setDragging(false);
        else if (t === 'drop') {
          setDragging(false);
          e.payload.paths.filter((p) => MEDIA.includes(p.split('.').pop()?.toLowerCase() ?? '')).forEach(start);
        }
      });
    }
    return () => {
      un1.then((f) => f());
      un2.then((f) => f());
      un3.then((f) => f());
      un4.then((f) => f());
      un5.then((f) => f());
      [un6, un7, un8, un9, un10, un11, un12].forEach((u) => u.then((f) => f()));
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const showSource = (s: CallSource) => {
    if (s.kind === 'dictation') {
      onDictation?.(s);
      return;
    }
    setQuery('');
    setOpenId(s.id);
    setFocus({ id: s.id, atMs: s.atMs, summary: s.summary, quote: s.quote, key: Date.now() });
  };

  useEffect(() => {
    if (open?.source) showSource(open.source);
    else if (open) setOpenId(open.id);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  const added = (t: Transcript) => {
    setItems((xs) => [t, ...xs.filter((x) => x.id !== t.id)]);
    setOpenId(t.id);
  };

  function start(path: string) {
    if (busyRef.current.has(path)) return;
    busyRef.current.add(path);
    setJobs((js) => [...js, { key: path, name: fileName(path) }]);
    api
      .transcribeFile(path)
      .then(added)
      .catch((e) => toast(String(e)))
      .finally(() => {
        busyRef.current.delete(path);
        setJobs((js) => js.filter((j) => j.key !== path));
      });
  }

  const pick = async () => {
    if (!inTauri) return start('C:\\Users\\you\\Videos\\Team call.mp4');
    const picked = await openDialog({ multiple: true, title: 'Choose audio or video', filters: [{ name: 'Audio and video', extensions: MEDIA }] });
    if (!picked) return;
    (Array.isArray(picked) ? picked : [picked]).forEach(start);
  };

  // How it goes comes back as events (above), whoever started or stopped it.
  const toggleMeeting = () => {
    if (recording) api.meetingStop().catch(() => {});
    else api.meetingStart().catch((e) => toast(String(e)));
  };

  const blocked = missingKeys.length > 0;
  const words = useMemo(() => searchWords(query), [query]);
  const found = useMemo(() => (words.length ? items.filter((t) => matches(t, words)) : items), [items, words]);
  // A call being finished shows its progress on its live transcript.
  const shownJobs = live !== null ? jobs.filter((j) => j.key !== 'meeting') : jobs;

  return (
    <div className="page">
      <p className="eyebrow">Recordings and meetings</p>
      <h1 className="title">Transcribe</h1>

      <div className="tx-actions">
        <button className={`card tx-drop ${dragging ? 'over' : ''}`} onClick={pick} disabled={blocked}>
          <span className="tx-art" aria-hidden="true">
            <svg width="53" height="50" viewBox="0 0 58 52" fill="none">
              <rect x="1" y="13" width="34" height="39" rx="6" transform="rotate(-12 1 13)" fill="#ed9a21" />
              <path fill="#fff8df" stroke="#ad650e" strokeWidth="1.5" d="M17 8Q17 2 23 2H41L53 14V42Q53 48 47 48H23Q17 48 17 42Z" />
              <path d="M41 2V9Q41 14 46 14H53" fill="#ffcf49" stroke="#ad650e" strokeWidth="1.5" />
              <path d="M24 26v4m5-8v12m6-16v20m6-14v8m5-6v4" stroke="#b56410" strokeWidth="3" strokeLinecap="round" />
            </svg>
          </span>
          <div className="label">Transcribe a file</div>
          <div className="sub">Drop an audio or video file here, or click to choose one.</div>
        </button>
        <button className={`card tx-drop meeting ${recording ? 'live' : ''}`} onClick={toggleMeeting} disabled={blocked && !recording}>
          <span className="tx-art" aria-hidden="true">
            <Bird size={51} />
            {recording ? (
              <span className="tx-level" style={{ transform: `scale(${0.6 + Math.min(1, level * 3) * 0.6})` }} />
            ) : <Voiceprint />}
          </span>
          <div className="label">{recording ? `Recording ${clock(secs)}` : hearsComputer ? 'Record a call' : 'Record a meeting'}</div>
          {recording ? (
            <>
              <div className="tx-meters" aria-hidden>
                <Meter label="You" level={level} />
                {themLevel !== null && <Meter label="Them" level={themLevel} />}
              </div>
              <div className="sub">Click to stop. The transcript fills in below as you talk.</div>
            </>
          ) : (
            <div className="sub">
              {hearsComputer
                ? 'Transcribe both sides live using your mic and computer audio. No bot joins.'
                : 'Use your microphone to transcribe the room. Put calls on speaker.'}
            </div>
          )}
        </button>
      </div>
      {blocked && <div className="sub muted" style={{ marginTop: 10, fontSize: 13 }}>Add your API key in Voice &amp; AI to transcribe.</div>}

      {live !== null && (
        <LiveTranscript
          lines={live}
          recording={recording}
          speaking={speaking}
          problem={liveProblem}
          twoSided={themLevel !== null}
          finishing={jobs.find((j) => j.key === 'meeting')?.progress}
        />
      )}

      {shownJobs.length > 0 && (
        <div className="card list" style={{ marginTop: 14 }}>
          {shownJobs.map((j) => {
            const p = j.progress;
            const pct = p && p.total ? Math.round((p.done / p.total) * 100) : 4;
            return (
              <div key={j.key} className="row-item" style={{ flexDirection: 'column', alignItems: 'stretch', gap: 8 }}>
                <div style={{ display: 'flex', justifyContent: 'space-between', gap: 12 }}>
                  <div className="label" style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
                    {j.name}
                  </div>
                  <div className="sub" style={{ flex: 'none' }}>
                    {stageText(p)}
                  </div>
                </div>
                <div className="progress">
                  <span style={{ width: `${Math.max(4, pct)}%` }} />
                </div>
              </div>
            );
          })}
        </div>
      )}

      {(items.some((t) => t.text.trim()) || history.some((e) => !e.error && e.text.trim())) && <Ask onSource={showSource} />}

      <div className="tx-list-head">
        <h3 className="section-title">Transcripts</h3>
        {items.length > 1 && (
          <label className="tx-search">
            <Icon name="search" size={15} />
            <input
              value={query}
              placeholder="Search calls and files"
              aria-label="Search transcripts"
              onChange={(e) => setQuery(e.target.value)}
              onKeyDown={(e) => e.key === 'Escape' && setQuery('')}
            />
            {query && (
              <button className="tx-search-clear" aria-label="Clear search" onClick={() => setQuery('')}>
                <Icon name="x" size={13} />
              </button>
            )}
          </label>
        )}
      </div>
      {items.length === 0 ? (
        <div className="card pad muted" style={{ fontSize: 14 }}>
          Your transcripts will appear here. They stay on this computer.
        </div>
      ) : found.length === 0 ? (
        <div className="card pad muted" style={{ fontSize: 14 }}>
          Nothing matches “{query.trim()}”.
        </div>
      ) : (
        <div className="card list">
          {found.map((t) => (
            <TranscriptRow
              key={t.id}
              t={t}
              open={openId === t.id}
              noting={noting.has(t.id)}
              words={words}
              focus={focus?.id === t.id ? focus : null}
              onToggle={() => setOpenId(openId === t.id ? null : t.id)}
              onChange={(n) => setItems((xs) => xs.map((x) => (x.id === n.id ? n : x)))}
              onDelete={() => {
                setItems((xs) => xs.filter((x) => x.id !== t.id));
                api.transcriptDelete(t.id).catch(() => {});
              }}
            />
          ))}
        </div>
      )}
    </div>
  );
}

/** Where to take the reader in a transcript: a source of an answer. `key`
 * changes each time it's asked for, so the same source can be shown again. */
interface Focus {
  id: string;
  atMs: number | null;
  summary: boolean;
  quote: string;
  key: number;
}

function TranscriptRow({
  t,
  open,
  noting,
  words,
  focus,
  onToggle,
  onChange,
  onDelete,
}: {
  t: Transcript;
  open: boolean;
  /** Its summary is being written. */
  noting: boolean;
  /** Search words to mark in it. */
  words: string[];
  focus: Focus | null;
  onToggle: () => void;
  onChange: (t: Transcript) => void;
  onDelete: () => void;
}) {
  const { toast } = useStore();
  const [tab, setTab] = useState<'summary' | 'text'>(t.summary ? 'summary' : 'text');
  const [summarizing, setSummarizing] = useState(false);
  const [title, setTitle] = useState(t.title);
  const [them, setThem] = useState(t.themName ?? '');
  // A call's summary and title can arrive after it's saved.
  useEffect(() => setTitle(t.title), [t.title]);
  useEffect(() => {
    if (noting) setTab('summary');
  }, [noting]);
  const rowRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!focus) return;
    setTab(focus.summary && t.summary ? 'summary' : 'text');
    // A call's line scrolls itself into view (Dialogue); anything else
    // brings the transcript up.
    if (focus.summary || focus.atMs === null || !(t.lines ?? []).length) {
      requestAnimationFrame(() => rowRef.current?.scrollIntoView({ behavior: scrollBehavior(), block: 'start' }));
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [focus?.key]);
  // The call's recording, while the call is open and its recording kept.
  const [player, setPlayer] = useState<CallPlayer | null>(null);
  useEffect(() => {
    if (!open || !t.audio) {
      setPlayer(null);
      return;
    }
    const p = new CallPlayer(t.id);
    setPlayer(p);
    return () => p.destroy();
  }, [open, t.id, t.audio]);
  const snippet = words.length ? snippetFor(t, words) : null;
  const lines = t.lines ?? [];
  const playingLine = usePlayingLine(player, lines);
  const twoSided = lines.some((l) => l.side === 'them');
  const count = (x: string) => x.split(/\s+/).filter(Boolean).length;
  const wordCount = lines.length ? lines.reduce((n, l) => n + count(l.text), 0) : count(t.text);
  const when = new Date(t.createdAt).toLocaleDateString(undefined, { month: 'short', day: 'numeric' });

  const summarize = async () => {
    setSummarizing(true);
    try {
      const n = await api.transcriptSummarize(t.id);
      onChange(n);
      setTab('summary');
    } catch (e) {
      toast(String(e));
    } finally {
      setSummarizing(false);
    }
  };

  const save = async () => {
    if (!inTauri) return toast('Saved');
    const path = await saveDialog({
      defaultPath: `${t.title.replace(/[\\/:*?"<>|]/g, '')}.md`,
      filters: [
        { name: 'Markdown', extensions: ['md'] },
        { name: 'Text', extensions: ['txt'] },
      ],
    });
    if (!path) return;
    try {
      const body = path.toLowerCase().endsWith('.txt')
        ? t.summary
          ? `${t.title}\n\nSummary\n\n${t.summary}\n\nTranscript\n\n${t.text}\n`
          : `${t.title}\n\n${t.text}\n`
        : await api.transcriptMarkdown(t.id);
      await api.saveText(path, body);
      toast('Saved');
    } catch (e) {
      toast(String(e));
    }
  };

  const nameThem = () => {
    const v = them.trim();
    if (v === (t.themName ?? '')) return;
    api
      .transcriptThemName(t.id, v)
      .then((n) => n && onChange(n))
      .catch(() => {});
  };

  const deleteAudio = () => {
    api
      .transcriptDeleteAudio(t.id)
      .then((n) => {
        if (n) onChange(n);
        toast('Recording deleted. The transcript stays.');
      })
      .catch((e) => toast(String(e)));
  };

  return (
    <div ref={rowRef} className={`tx-row ${open ? 'open' : ''}`}>
      <button className="tx-head" aria-expanded={open} onClick={onToggle}>
        <span className="tx-kind">
          <Icon name={t.source === 'meeting' ? 'mic' : 'file'} size={16} />
        </span>
        <div className="grow" style={{ minWidth: 0 }}>
          <div className="label" style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
            {t.title}
          </div>
          <div className="sub">
            {when} · {clock(Math.round(t.durationMs / 1000))} · {wordCount.toLocaleString()} words
          </div>
          {t.event && t.event.people.length > 0 && (
            <div className="sub tx-people">with {t.event.people.join(', ')}</div>
          )}
          {snippet && <div className="sub tx-snippet">{marked(snippet, words)}</div>}
        </div>
        {noting ? <span className="tag">Summarizing…</span> : t.summary && <span className="tag accent">Summary</span>}
        <Icon name="expand" size={17} />
      </button>
      {open && (
        <div className="tx-body">
          <input
            className="input"
            value={title}
            aria-label="Title"
            onChange={(e) => setTitle(e.target.value)}
            onBlur={() => {
              const v = title.trim();
              if (v && v !== t.title) {
                onChange({ ...t, title: v });
                api.transcriptRename(t.id, v).catch(() => {});
              } else setTitle(t.title);
            }}
          />
          {player && <PlayerBar player={player} lines={lines} />}
          <div className="tx-tabs">
            <button className={tab === 'summary' ? 'on' : ''} onClick={() => setTab('summary')}>
              Summary
            </button>
            <button className={tab === 'text' ? 'on' : ''} onClick={() => setTab('text')}>
              Transcript
            </button>
            {player && !player.error && !player.started && tab === 'text' && lines.length > 0 && (
              <span className="tx-hint">Click a line to hear it</span>
            )}
          </div>
          {tab === 'summary' ? (
            t.summary ? (
              <div className="tx-text">
                <Markdownish text={t.summary} />
              </div>
            ) : noting ? (
              <div className="tx-empty">
                <div className="muted" style={{ fontSize: 14 }}>Writing the key points, decisions and action items…</div>
              </div>
            ) : (
              <div className="tx-empty">
                <div className="muted" style={{ fontSize: 14 }}>Get the key points, decisions and action items.</div>
                <button className="btn gradient" disabled={summarizing} onClick={summarize}>
                  <Icon name="sparkle" />
                  {summarizing ? 'Summarizing…' : 'Summarize'}
                </button>
              </div>
            )
          ) : (
            <>
              {twoSided && (
                <label className="tx-them">
                  <span>Other side</span>
                  <input
                    className="input"
                    value={them}
                    placeholder="Them"
                    aria-label="Name for the other side"
                    onChange={(e) => setThem(e.target.value)}
                    onBlur={nameThem}
                    onKeyDown={(e) => e.key === 'Enter' && (e.target as HTMLInputElement).blur()}
                  />
                </label>
              )}
              {lines.length > 0 ? (
                <Dialogue
                  lines={lines}
                  them={t.themName || 'Them'}
                  labels={twoSided}
                  words={words}
                  focus={focus && !focus.summary && focus.atMs !== null ? { atMs: focus.atMs, key: focus.key } : null}
                  playing={playingLine}
                  onPlay={player && !player.error ? (i) => player.play(lines[i].startMs) : undefined}
                />
              ) : (
                <div className="tx-text plain">
                  {t.text ? (
                    focus && !focus.summary ? quoted(t.text, focus.quote, words) : marked(t.text, words)
                  ) : (
                    <span className="muted">No speech was found.</span>
                  )}
                </div>
              )}
            </>
          )}
          <div className="tx-foot">
            <button
              className="btn ghost"
              onClick={() => {
                api.copyText(tab === 'summary' && t.summary ? t.summary : t.text).then(() => toast('Copied'));
              }}
            >
              <Icon name="copy" /> Copy
            </button>
            <button className="btn ghost" onClick={save}>
              <Icon name="file" /> Save
            </button>
            {t.summary && (
              <button className="btn quiet" disabled={summarizing} onClick={summarize}>
                {summarizing ? 'Summarizing…' : 'Summarize again'}
              </button>
            )}
            <div style={{ flex: 1 }} />
            {t.audio && (
              <button className="btn quiet" onClick={deleteAudio} title="Keeps the transcript, deletes the audio">
                Delete recording
              </button>
            )}
            <button className="btn quiet danger" onClick={onDelete}>
              <Icon name="trash" /> Delete
            </button>
          </div>
        </div>
      )}
    </div>
  );
}

/** A live level bar with its side's name, while a call records. */
function Meter({ label, level }: { label: string; level: number }) {
  return (
    <div className="tx-meter">
      <span>{label}</span>
      <span className="bar">
        <span style={{ width: `${Math.min(100, Math.round(Math.sqrt(level) * 220))}%` }} />
      </span>
    </div>
  );
}

/** A level above which the meters count a side as talking. */
const SPEAKING = 0.004;

/** The call's lines while it records: each appears a few seconds after its
 * speaker pauses, and the view keeps to the newest unless scrolled back. */
function LiveTranscript({
  lines,
  recording,
  speaking,
  problem,
  twoSided,
  finishing,
}: {
  lines: CallLine[];
  recording: boolean;
  speaking: 'me' | 'them' | null;
  problem: string | null;
  twoSided: boolean;
  finishing?: FilesProgress;
}) {
  const who = speaking === 'me' ? 'You' : speaking === 'them' ? 'Them' : '';
  return (
    <div className="card tx-live">
      <div className="tx-live-head">
        <span className={`tx-live-dot ${recording ? 'on' : ''}`} />
        <span className="label">{recording ? 'Live transcript' : 'Finishing the last lines'}</span>
        {!recording && <span className="sub muted">{finishing?.stage === 'waiting' ? stageText(finishing) : finishingText(finishing)}</span>}
        {problem && recording && <span className="sub warn">Couldn’t transcribe a part yet ({problem}). CommaBird tries again at the end.</span>}
      </div>
      {lines.length === 0 ? (
        <div className="sub muted tx-live-empty">
          {recording ? 'Lines show up here a few seconds after each person finishes talking.' : 'Transcribing…'}
        </div>
      ) : (
        <Dialogue
          lines={lines}
          them="Them"
          labels={twoSided}
          follow
          tail={
            recording && speaking ? (
              <div className={`tx-line ${speaking} tx-typing`}>
                <span className="tx-time" />
                <span className="tx-who">{twoSided ? who : ''}</span>
                <span className="tx-said">
                  <i />
                  <i />
                  <i />
                </span>
              </div>
            ) : null
          }
        />
      )}
    </div>
  );
}

/** A call as dialogue: each turn with its time and who spoke. A person
 * carrying on over several lines shows their name once. `follow` keeps the
 * newest line in view as lines arrive, unless the reader scrolled back. */
function Dialogue({
  lines,
  them,
  labels = true,
  follow = false,
  tail,
  words = [],
  focus = null,
  playing = null,
  onPlay,
}: {
  lines: CallLine[];
  them: string;
  labels?: boolean;
  follow?: boolean;
  tail?: ReactElement | null;
  /** Search words to mark. */
  words?: string[];
  /** A line to bring into view and light up: the one at this time. */
  focus?: { atMs: number; key: number } | null;
  /** The line the recording is at, and whether it's playing. */
  playing?: { index: number; on: boolean } | null;
  /** Plays the recording from a line (lines are clickable when given). */
  onPlay?: (index: number) => void;
}) {
  const box = useRef<HTMLDivElement>(null);
  // Keep the playing line in view as playback moves on, unless the reader
  // has scrolled away from it to read elsewhere.
  const shown = useRef(-1);
  useEffect(() => {
    const el = box.current;
    const i = playing?.on ? playing.index : -1;
    const was = shown.current;
    shown.current = i;
    if (!el || i < 0 || i === was) return;
    const line = el.querySelector<HTMLElement>(`[data-i="${i}"]`);
    const prev = was >= 0 ? el.querySelector<HTMLElement>(`[data-i="${was}"]`) : null;
    if (!line) return;
    const view = el.getBoundingClientRect();
    const inView = (e: HTMLElement) => {
      const r = e.getBoundingClientRect();
      return r.bottom > view.top && r.top < view.bottom;
    };
    const r = line.getBoundingClientRect();
    const fits = r.top >= view.top && r.bottom <= view.bottom;
    if (fits || (prev && !inView(prev))) return;
    el.scrollBy({ top: r.top - view.top - el.clientHeight / 3, behavior: scrollBehavior() });
  }, [playing?.index, playing?.on]);
  const atEnd = useRef(true);
  useEffect(() => {
    const el = box.current;
    if (follow && el && atEnd.current) el.scrollTo({ top: el.scrollHeight, behavior: scrollBehavior() });
  }, [follow, lines.length, tail !== null && tail !== undefined]);
  // The line the focus time falls in (or the last one starting before it).
  const focused = focus ? lines.reduce((best, l, i) => (l.startMs <= focus.atMs ? i : best), 0) : -1;
  useEffect(() => {
    if (!focus) return;
    const line = box.current?.querySelector<HTMLElement>(`[data-i="${focused}"]`);
    requestAnimationFrame(() => line?.scrollIntoView({ behavior: scrollBehavior(), block: 'center' }));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [focus?.key]);
  return (
    <div
      ref={box}
      className="tx-text tx-lines"
      onScroll={(e) => {
        const el = e.currentTarget;
        atEnd.current = el.scrollHeight - el.scrollTop - el.clientHeight < 40;
      }}
    >
      {lines.map((l, i) => {
        const same = i > 0 && lines[i - 1].side === l.side;
        const here = playing && playing.index === i ? (playing.on ? 'playing' : 'paused') : '';
        const play = onPlay
          ? {
              role: 'button',
              tabIndex: 0,
              title: 'Play from here',
              onClick: () => {
                // Selecting words to copy isn't a click to play.
                if (window.getSelection()?.toString()) return;
                onPlay(i);
              },
              onKeyDown: (e: ReactKeyboardEvent) => {
                if (e.key === 'Enter' || e.key === ' ') {
                  e.preventDefault();
                  onPlay(i);
                }
              },
            }
          : {};
        return (
          <div
            key={`${l.side}${l.startMs}${i === focused ? focus?.key : ''}`}
            data-i={i}
            className={`tx-line ${l.side} ${same ? 'cont' : ''} ${follow ? 'fresh' : ''} ${i === focused ? 'focus' : ''} ${onPlay ? 'can-play' : ''} ${here}`}
            {...play}
          >
            {onPlay && <span className="tx-cue">{here === 'playing' ? <PlayingBars /> : <Icon name="play" size={11} />}</span>}
            <span className="tx-time">{clock(Math.floor(l.startMs / 1000))}</span>
            <span className="tx-who">{same || !labels ? '' : l.side === 'me' ? 'You' : them}</span>
            <span className="tx-said">{marked(l.text, words)}</span>
          </div>
        );
      })}
      {tail}
    </div>
  );
}

/** The line a call's recording is at: the latest one started that's still
 * going (or just ended), once the recording has been played. Updates only
 * when that line changes, so a long transcript isn't redrawn as it plays. */
function usePlayingLine(player: CallPlayer | null, lines: CallLine[]): { index: number; on: boolean } | null {
  const [at, setAt] = useState<{ index: number; on: boolean } | null>(null);
  useEffect(() => {
    if (!player) {
      setAt(null);
      return;
    }
    const update = () => {
      if (!player.started) return setAt(null);
      const pos = player.position();
      let index = -1;
      for (let i = 0; i < lines.length && lines[i].startMs <= pos + 40; i++) {
        if (pos < lines[i].endMs + 400) index = i;
      }
      const on = player.playing;
      setAt((a) => (a && a.index === index && a.on === on ? a : index < 0 ? null : { index, on }));
    };
    update();
    return player.subscribe(update);
  }, [player, lines]);
  return at;
}

/** Three little bars moving, for the line that's playing. */
function PlayingBars() {
  return (
    <span className="tx-eq" aria-hidden>
      <i />
      <i />
      <i />
    </span>
  );
}

/** Play, pause and a scrub bar for a saved call. The bar shows who spoke
 * when (you below, them above), brighter where it has played. */
function PlayerBar({ player, lines }: { player: CallPlayer; lines: CallLine[] }) {
  const [, redraw] = useReducer((n: number) => n + 1, 0);
  // Redraw once on subscribing too: the recording's details can arrive
  // before this effect runs (a fast computer answers within the first frame).
  useEffect(() => {
    const off = player.subscribe(redraw);
    redraw();
    return off;
  }, [player]);
  const track = useRef<HTMLDivElement>(null);
  const played = useRef<HTMLDivElement>(null);
  const head = useRef<HTMLDivElement>(null);
  const now = useRef<HTMLSpanElement>(null);
  /** Where the reader is dragging to, while dragging. */
  const drag = useRef<number | null>(null);
  const duration = player.durationMs;
  const twoSided = lines.some((l) => l.side === 'them');

  const paint = (ms: number) => {
    const pct = duration > 0 ? Math.min(100, (ms / duration) * 100) : 0;
    if (played.current) played.current.style.clipPath = `inset(0 ${100 - pct}% 0 0)`;
    if (head.current) head.current.style.left = `${pct}%`;
    if (now.current) now.current.textContent = clock(Math.floor(ms / 1000));
  };
  // Smooth while playing; one paint otherwise.
  useEffect(() => {
    let raf = 0;
    const loop = () => {
      paint(drag.current ?? player.position());
      if (player.playing) raf = requestAnimationFrame(loop);
    };
    loop();
    return () => cancelAnimationFrame(raf);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [player, player.playing, duration]);

  const msAt = (x: number) => {
    const r = track.current!.getBoundingClientRect();
    return Math.max(0, Math.min(1, (x - r.left) / r.width)) * duration;
  };

  if (player.error) {
    return (
      <div className="tx-player off">
        <span className="sub muted">{player.error}</span>
      </div>
    );
  }
  const lanes = (cls: string) => (
    <svg className={cls} viewBox="0 0 1000 20" preserveAspectRatio="none" aria-hidden>
      {duration > 0 &&
        lines.map((l, i) => (
          <rect
            key={i}
            className={l.side}
            x={(l.startMs / duration) * 1000}
            width={Math.max(2, ((l.endMs - l.startMs) / duration) * 1000)}
            y={!twoSided ? 4 : l.side === 'them' ? 1 : 11}
            height={twoSided ? 8 : 12}
            rx={2}
          />
        ))}
    </svg>
  );
  return (
    <div className={`tx-player ${player.playing ? 'on' : ''}`}>
      <button
        className={`tx-play ${player.loading ? 'loading' : ''}`}
        onClick={() => player.toggle()}
        aria-label={player.playing ? 'Pause' : 'Play'}
        title={player.playing ? 'Pause' : 'Play the call'}
        disabled={!player.info}
      >
        <Icon name={player.playing ? 'pause' : 'play'} size={16} />
      </button>
      <span className="tx-clock">
        <span ref={now}>0:00</span>
      </span>
      <div
        ref={track}
        className="tx-track"
        role="slider"
        tabIndex={0}
        aria-label="Position in the call"
        aria-valuemin={0}
        aria-valuemax={Math.round(duration / 1000)}
        aria-valuenow={Math.round(player.position() / 1000)}
        onPointerDown={(e) => {
          if (!duration) return;
          e.currentTarget.setPointerCapture(e.pointerId);
          drag.current = msAt(e.clientX);
          paint(drag.current);
        }}
        onPointerMove={(e) => {
          if (drag.current === null) return;
          drag.current = msAt(e.clientX);
          paint(drag.current);
        }}
        onPointerUp={() => {
          if (drag.current === null) return;
          const to = drag.current;
          drag.current = null;
          player.seek(to);
          paint(to);
        }}
        onPointerCancel={() => {
          drag.current = null;
          paint(player.position());
        }}
        onKeyDown={(e) => {
          const step = e.key === 'ArrowRight' ? 5000 : e.key === 'ArrowLeft' ? -5000 : 0;
          if (e.key === ' ' || e.key === 'Enter') {
            e.preventDefault();
            player.toggle();
          } else if (step) {
            e.preventDefault();
            player.seek(player.position() + step);
            paint(player.position());
          }
        }}
      >
        {lanes('tx-lanes')}
        <div ref={played} className="tx-played">
          {lanes('tx-lanes lit')}
        </div>
        <div ref={head} className="tx-head-mark" />
      </div>
      <span className="tx-clock end">{clock(Math.round(duration / 1000))}</span>
    </div>
  );
}

/** Headings, bullets and bold, which is all the summary prompt asks for. */
function Markdownish({ text }: { text: string }) {
  const bold = (s: string) => s.split(/\*\*(.+?)\*\*/g).map((part, i) => (i % 2 ? <b key={i}>{part}</b> : part));
  const out: ReactElement[] = [];
  let list: string[] = [];
  const flush = () => {
    if (list.length) out.push(<ul key={out.length}>{list.map((l, i) => <li key={i}>{bold(l)}</li>)}</ul>);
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
    if (h) out.push(<h4 key={out.length}>{bold(h[1])}</h4>);
    else out.push(<p key={out.length}>{bold(line)}</p>);
  }
  flush();
  return <>{out}</>;
}

/** The words of a search, lower case. */
function searchWords(query: string): string[] {
  return query.toLowerCase().split(/\s+/).filter(Boolean);
}

/** Everything a search looks through in a transcript. */
function haystack(t: Transcript): string {
  return `${t.title}\n${t.themName ?? ''}\n${(t.event?.people ?? []).join(' ')}\n${t.summary ?? ''}\n${t.text}`.toLowerCase();
}

/** A transcript matches when every word of the search is in it somewhere. */
function matches(t: Transcript, words: string[]): boolean {
  const h = haystack(t);
  return words.every((w) => h.includes(w));
}

/** A bit of the transcript around the first word searched for, when it's in
 * the words said (a match in the title shows already). */
function snippetFor(t: Transcript, words: string[]): string | null {
  const text = t.text.replace(/\s+/g, ' ');
  const lower = text.toLowerCase();
  const at = words.map((w) => lower.indexOf(w)).filter((i) => i >= 0).sort((a, b) => a - b)[0];
  if (at === undefined) return null;
  const from = Math.max(0, lower.lastIndexOf(' ', Math.max(0, at - 50)) + 1);
  const to = Math.min(text.length, at + 90);
  const cut = text.slice(from, to).replace(/^(You|Them|[^:]{1,30}):\s*/, '');
  return `${from > 0 ? '…' : ''}${cut}${to < text.length ? '…' : ''}`;
}

/** Plain text with the quote of an answer's source lit up. */
function quoted(text: string, quote: string, words: string[]): ReactNode {
  const q = quote.replace(/…$/, '').trim();
  const at = q ? text.indexOf(q) : -1;
  if (at < 0) return marked(text, words);
  return (
    <>
      {marked(text.slice(0, at), words)}
      <mark className="focus" ref={(el) => el?.scrollIntoView({ behavior: scrollBehavior(), block: 'center' })}>
        {text.slice(at, at + q.length)}
      </mark>
      {marked(text.slice(at + q.length), words)}
    </>
  );
}

/** Text with the searched-for words marked. */
function marked(text: string, words: string[]): ReactNode {
  if (!words.length) return text;
  const re = new RegExp(`(${words.map((w) => w.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')).join('|')})`, 'gi');
  return text.split(re).map((part, i) => (i % 2 ? <mark key={i}>{part}</mark> : part));
}
