import { useEffect, useMemo, useRef, useState } from 'react';
import { api, isMac, onPicked, PLATFORM, type AppInfo, type IgnoredApp } from './api';
import { Icon, scrollBehavior } from './components';
import { useStore } from './store';

/** An app's icon, or its first letter on a gradient tile when it has none. */
export function AppIcon({ icon, name, size = 36 }: { icon?: string | null; name: string; size?: number }) {
  const [broken, setBroken] = useState(false);
  if (icon && !broken) return <img className="app-icon" src={icon} alt="" width={size} height={size} onError={() => setBroken(true)} />;
  return (
    <span className="app-icon letter" style={{ width: size, height: size, fontSize: size * 0.44 }}>
      {name.trim().slice(0, 1).toUpperCase() || '?'}
    </span>
  );
}

/** "obs64.exe", "com.tinyspeck.slackmacgap", "/usr/bin/mousepad". */
function detail(a: IgnoredApp): string {
  if (a.platform === 'windows') return a.path.split(/[\\/]/).pop() || `${a.app}.exe`;
  if (a.platform === 'macos') return a.app;
  return a.path || a.app;
}

const same = (a: IgnoredApp, b: IgnoredApp) => a.platform === b.platform && a.app.toLowerCase() === b.app.toLowerCase();

/** How many open apps show before "Show all". */
const FEW = 9;

/**
 * Apps CommaBird stays out of. Pick one by pointing at its window, or from the
 * apps that are open now.
 */
export function IgnoredApps() {
  const { prefs, updatePrefs, toast } = useStore();
  const mine = useMemo(() => prefs.ignoredApps.filter((a) => a.platform === PLATFORM), [prefs.ignoredApps]);
  const elsewhere = prefs.ignoredApps.length - mine.length;
  const [icons, setIcons] = useState<Record<string, string>>({});
  const [open, setOpen] = useState<AppInfo[] | null>(null);
  const [picking, setPicking] = useState(false);
  const [fresh, setFresh] = useState<string | null>(null);
  const [leaving, setLeaving] = useState<string | null>(null);
  const [query, setQuery] = useState('');
  const [all, setAll] = useState(false);
  const latest = useRef(prefs.ignoredApps);
  latest.current = prefs.ignoredApps;
  const card = useRef<HTMLDivElement>(null);

  // Icons for the list (saved ones show even when the app is closed).
  const ids = mine.map((a) => a.app).join('\n');
  useEffect(() => {
    if (!mine.length) return;
    api
      .appIcons(mine)
      .then((m) => setIcons((i) => ({ ...i, ...m })))
      .catch(() => {});
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [ids]);

  // What's open now, again whenever CommaBird comes back to the front.
  useEffect(() => {
    const load = () =>
      api
        .runningApps()
        .then((list) => {
          setOpen(list);
          setIcons((i) => ({ ...i, ...Object.fromEntries(list.filter((a) => a.icon).map((a) => [a.app, a.icon!])) }));
        })
        .catch(() => setOpen([]));
    load();
    window.addEventListener('focus', load);
    return () => window.removeEventListener('focus', load);
  }, []);

  const add = (a: AppInfo) => {
    if (a.icon) setIcons((i) => ({ ...i, [a.app]: a.icon! }));
    setFresh(a.app);
    window.setTimeout(() => setFresh((f) => (f === a.app ? null : f)), 2200);
    if (latest.current.some((x) => same(x, a))) {
      toast(`${a.name} is already on the list`);
      return;
    }
    const entry: IgnoredApp = { app: a.app, name: a.name, path: a.path, platform: a.platform };
    updatePrefs({ ignoredApps: [...latest.current, entry] }).then((err) => {
      if (!err) toast(`CommaBird will stay out of ${a.name}`);
    });
  };

  const remove = (a: IgnoredApp) => {
    setLeaving(a.app);
    window.setTimeout(() => {
      updatePrefs({ ignoredApps: latest.current.filter((x) => !same(x, a)) });
      setLeaving(null);
    }, 200);
  };

  // The pick ends with an app (or nothing, when cancelled).
  useEffect(() => {
    const off = onPicked((a) => {
      setPicking(false);
      if (a) {
        add(a);
        card.current?.scrollIntoView({ behavior: scrollBehavior(), block: 'nearest' });
      }
    });
    return () => {
      off.then((f) => f());
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    if (!picking) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') cancel();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [picking]);

  const pick = () => {
    setPicking(true);
    api.pickWindowStart().catch((e) => {
      setPicking(false);
      toast(String(e));
    });
  };
  const cancel = () => {
    setPicking(false);
    api.pickWindowCancel().catch(() => {});
  };

  const candidates = (open ?? []).filter((a) => !mine.some((m) => same(m, a)));
  const q = query.trim().toLowerCase();
  const matching = q ? candidates.filter((a) => a.name.toLowerCase().includes(q) || a.app.includes(q)) : candidates;
  const shown = all || q ? matching : matching.slice(0, FEW);

  return (
    <div className={`card ignore ${picking ? 'is-picking' : ''}`} ref={card}>
      <div className="ignore-head">
        <div className="grow">
          <div className="label">Apps CommaBird ignores</div>
          <div className="sub">
            In these apps your hotkey goes straight to the app, as if CommaBird weren’t running. No pill, no sounds. Handy for games, design tools and
            remote desktops.
          </div>
        </div>
        {!picking && (
          <button className="btn gradient pick-btn" onClick={pick}>
            <Icon name="target" size={17} />
            Pick a window
          </button>
        )}
      </div>

      {picking && (
        <div className="picking">
          <div className="reticle" aria-hidden>
            <span />
            <span />
            <Icon name="target" size={22} />
          </div>
          <div className="grow">
            <div className="label">Point at the app you want CommaBird to ignore</div>
            <div className="sub">
              A frame follows your mouse. Click a window to pick its app, or switch to it with {isMac ? '⌘ Tab' : 'Alt+Tab'}. Esc cancels.
            </div>
          </div>
          <button className="btn ghost" onClick={cancel}>
            Cancel
          </button>
        </div>
      )}

      {mine.length > 0 ? (
        <div className="ignore-list">
          {mine.map((a) => (
            <div key={a.app} className={`ignore-row ${fresh === a.app ? 'fresh' : ''} ${leaving === a.app ? 'leaving' : ''}`}>
              <AppIcon icon={icons[a.app]} name={a.name} />
              <div className="grow">
                <div className="label">{a.name}</div>
                <div className="sub mono">{detail(a)}</div>
              </div>
              <span className="tag">Hotkey off</span>
              <button className="icon-btn" title={`Stop ignoring ${a.name}`} aria-label={`Stop ignoring ${a.name}`} onClick={() => remove(a)}>
                <Icon name="x" size={16} />
              </button>
            </div>
          ))}
        </div>
      ) : (
        !picking && (
          <div className="ignore-empty">
            <div className="empty-mark" aria-hidden>
              <Icon name="check" size={20} />
            </div>
            <div>
              <div className="label">CommaBird works in every app</div>
              <div className="sub">Pick a window, or choose one of your open apps below.</div>
            </div>
          </div>
        )
      )}

      {open && candidates.length > 0 && (
        <div className="open-apps">
          <div className="open-head">
            <span className="presets-label">Open now</span>
            {candidates.length > FEW && (
              <input className="input open-search" placeholder="Find an app" value={query} onChange={(e) => setQuery(e.target.value)} spellCheck={false} />
            )}
          </div>
          <div className="app-grid">
            {shown.map((a) => (
              <button key={a.app} className="app-tile" onClick={() => add(a)} title={`Ignore ${a.name}`}>
                <AppIcon icon={a.icon} name={a.name} size={28} />
                <span className="nm">{a.name}</span>
                <span className="add">
                  <Icon name="plus" size={14} />
                </span>
              </button>
            ))}
            {q && matching.length === 0 && <div className="sub muted none">No open app called “{query.trim()}”.</div>}
          </div>
          {!q && matching.length > FEW && (
            <button className="link more" onClick={() => setAll(!all)}>
              {all ? 'Show fewer' : `Show all ${matching.length}`}
            </button>
          )}
        </div>
      )}

      {elsewhere > 0 && (
        <div className="ignore-foot">
          Plus {elsewhere} {elsewhere === 1 ? 'app' : 'apps'} on your other computers, kept in sync.
        </div>
      )}
    </div>
  );
}
