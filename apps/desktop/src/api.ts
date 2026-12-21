import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import type { CleanupStyle, HistoryEntry, NativeConfig, ProviderId, UserSettings } from '@commabird/core';

export interface AppStyle {
  /** Stable app id: lowercase exe name (Windows) or bundle id (Mac). */
  app: string;
  name: string;
  style: CleanupStyle;
}

export interface Snippet {
  trigger: string;
  text: string;
}

export type Platform = 'windows' | 'macos' | 'linux';

export interface DiagnosticPreview {
  report: { platform: Platform; version: string; events: string[] };
}

/** An app CommaBird stays out of. Ids only mean something on their own kind of computer. */
export interface IgnoredApp {
  /** Lowercase exe name (Windows), bundle id (Mac) or window class (Linux). */
  app: string;
  name: string;
  /** The program or .app it was picked from. */
  path: string;
  platform: Platform;
}

/** An app with its icon (a PNG data URL), as the picker and the open-apps list give it. */
export interface AppInfo extends IgnoredApp {
  icon: string | null;
}

export interface Prefs {
  hotkey: string;
  mic: string;
  restoreClipboard: boolean;
  sounds: boolean;
  perAppStyle: boolean;
  appStyles: AppStyle[];
  snippets: Snippet[];
  livePreview: boolean;
  commandMode: boolean;
  trailingSpace: boolean;
  liveTyping: boolean;
  screenContext: boolean;
  /** Mute the computer's sound while dictating. */
  muteWhileDictating: boolean;
  syncFolder: string;
  /** The account also carries API keys (one switch for the whole account). */
  syncKeys: boolean;
  /** In games: step aside, dictate into game chat, or behave as anywhere else. */
  gameMode: 'pause' | 'chat' | 'off';
  gameChatSend: boolean;
  /** Apps where the hotkey goes straight to the app and nothing shows. */
  ignoredApps: IgnoredApp[];
  /** Offer to record when a call app (Discord, Zoom, Teams…) starts using the mic. */
  offerCalls: boolean;
  /** Call apps the card never asks about again (its Never button). */
  neverOfferApps: string[];
  /** Stop recording a call once its app lets go of the mic. */
  stopAfterCall: boolean;
  /** Summarize each call (and name it) when it's saved. */
  callNotes: boolean;
  /** Keep the audio of the last 20 dictations, for Play and Try again. */
  keepDictationAudio: boolean;
  /** Offer to add a spelling the user fixed by hand right after dictating. */
  learnFixes: boolean;
  /** AI apps that use CommaBird (Claude, Cursor) may read calls and transcribed files. */
  mcpCalls: boolean;
  /** ...and dictations too. */
  mcpDictations: boolean;
  /** Mac: no Dock icon, only the menu bar one. */
  hideDockIcon: boolean;
}

/** Whether CommaBird may hear the computer's sound (to take it out of the mic). */
export type SystemAudioPermission = 'granted' | 'denied' | 'unknown' | 'unsupported';

export const DEFAULT_PREFS: Prefs = {
  hotkey: 'Ctrl+Alt+KeyJ',
  mic: '',
  restoreClipboard: true,
  sounds: true,
  perAppStyle: true,
  appStyles: [],
  snippets: [],
  livePreview: true,
  commandMode: true,
  trailingSpace: true,
  liveTyping: false,
  screenContext: false,
  muteWhileDictating: false,
  syncFolder: '',
  syncKeys: false,
  gameMode: 'pause',
  gameChatSend: false,
  ignoredApps: [],
  offerCalls: false,
  neverOfferApps: [],
  stopAfterCall: true,
  callNotes: true,
  keepDictationAudio: false,
  learnFixes: true,
  mcpCalls: false,
  mcpDictations: false,
  hideDockIcon: false,
};

/** A history entry plus what the desktop app knows about it. */
export type Dictation = HistoryEntry & {
  app?: string;
  appId?: string;
  style?: CleanupStyle;
  command?: boolean;
  /** Its audio is still kept (the last 20 are), for Play and Try again. */
  hasAudio?: boolean;
};

/** What the Rust side reads: the shared config plus per-app style prompts. */
export type DesktopConfig = NativeConfig & {
  stylePrompts: Record<CleanupStyle, string>;
  defaultStyle: CleanupStyle;
  cleanupAllowed: boolean;
};

export interface Bootstrap {
  chunkApis: string[];
  settings: Partial<UserSettings> | null;
  prefs: Prefs;
  onboarded: boolean;
  keys: Partial<Record<ProviderId, string>>;
  mics: string[];
  defaultMic: string | null;
  history: Dictation[];
  version: string;
  hotkeyError: string | null;
}

export type Phase = 'idle' | 'recording' | 'processing' | 'error';

export interface PhaseEvent {
  phase: Phase;
  message: string | null;
}

export const isMac = typeof navigator !== 'undefined' && /Mac/.test(navigator.userAgent);
/** Linux (X11). Otherwise it behaves like Windows: same default key, offline engines and tray. */
export const isLinux = !isMac && typeof navigator !== 'undefined' && /Linux/.test(navigator.userAgent) && !/Android/.test(navigator.userAgent);
export const OS = {
  keyStore: isMac ? 'your Mac’s Keychain' : isLinux ? 'your system keyring' : 'Windows Credential Manager',
  system: isMac ? 'macOS' : isLinux ? 'system' : 'Windows',
  tray: isMac ? 'menu bar' : 'tray',
  /** "on this Mac", "on this PC", "on this computer". */
  machine: isMac ? 'Mac' : isLinux ? 'computer' : 'PC',
};

export const PLATFORM: Platform = isMac ? 'macos' : isLinux ? 'linux' : 'windows';

/** True inside the desktop app; false when the UI is opened in a plain browser. */
export const inTauri = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;

const real = {
  bootstrap: () => invoke<Bootstrap>('bootstrap'),
  saveSettings: (settings: UserSettings, config: DesktopConfig, prefs: Prefs) =>
    invoke<void>('save_settings', { settings, config, prefs }),
  setOnboarded: (value: boolean) => invoke<void>('set_onboarded', { value }),
  prepareVoiceDetector: () => invoke<void>('prepare_voice_detector'),
  saveKey: (provider: ProviderId, key: string) => invoke<string>('save_key', { provider, key }),
  deleteKey: (provider: ProviderId) => invoke<void>('delete_key', { provider }),
  testKey: (provider: ProviderId, api: string, baseUrl: string, key?: string) =>
    invoke<void>('test_key', { provider, api, baseUrl, key: key ?? null }),
  toggleDictation: () => invoke<void>('toggle_dictation'),
  pauseHotkey: (paused: boolean) => invoke<void>('pause_hotkey', { paused }),
  windowKey: (code: string, down: boolean) => invoke<void>('window_key', { code, down }),
  presentApps: () => invoke<string[]>('present_apps'),
  runningApps: () => invoke<AppInfo[]>('running_apps'),
  appIcons: (apps: IgnoredApp[]) => invoke<Record<string, string>>('app_icons', { apps }),
  pickWindowStart: () => invoke<void>('pick_window_start'),
  pickWindowCancel: () => invoke<void>('pick_window_cancel'),
  listMics: () => invoke<{ devices: string[]; default: string | null }>('list_mics'),
  micTestStart: (mic: string) => invoke<void>('mic_test_start', { mic }),
  micTestStop: () => invoke<void>('mic_test_stop'),
  copyText: (text: string) => invoke<void>('copy_text', { text }),
  reviewDiagnostics: () => invoke<DiagnosticPreview>('review_diagnostics'),
  historyDelete: (id: string) => invoke<void>('history_delete', { id }),
  historyClear: () => invoke<void>('history_clear'),
  historyUpdate: (id: string, text: string) => invoke<void>('history_update', { id, text }),
  /** A kept dictation's audio: 16 kHz mono 16-bit little-endian samples. */
  dictationAudio: (id: string) => invoke<ArrayBuffer>('dictation_audio', { id }),
  /** Sends a kept dictation through again; the updated History entry. */
  dictationRetry: (id: string) => invoke<Dictation>('dictation_retry', { id }),
  aiToolsStatus: () => invoke<AiTools>('ai_tools_status'),
  aiToolsSet: (id: string, remove: boolean) => invoke<void>('ai_tools_set', { id, remove }),
  accessibilityGranted: () => invoke<boolean>('accessibility_granted'),
  openAccessibilitySettings: () => invoke<void>('open_accessibility_settings'),
  systemAudioPermission: () => invoke<SystemAudioPermission>('system_audio_permission'),
  requestSystemAudio: () => invoke<void>('request_system_audio'),
  localModels: () => invoke<LocalModel[]>('local_models'),
  llmStatus: () => invoke<LlmStatus>('llm_status'),
  appleAiStatus: () => invoke<AppleAiStatus>('apple_ai_status'),
  openAppleIntelligenceSettings: () => invoke<void>('open_apple_intelligence_settings'),
  appleSpeechStatus: (language: string) => invoke<AppleSpeechStatus>('apple_speech_status', { language }),
  appleSpeechPrepare: (language: string) => invoke<boolean>('apple_speech_prepare', { language }),
  syncStatus: () => invoke<SyncStatus>('sync_status'),
  syncNow: () => invoke<string | null>('sync_now'),
  accountStatus: () => invoke<AccountStatus>('account_status'),
  accountSignIn: () => invoke<AccountStatus>('account_sign_in'),
  accountCancelSignIn: () => invoke<void>('account_cancel_sign_in'),
  accountSignOut: () => invoke<AccountStatus>('account_sign_out'),
  accountDelete: () => invoke<AccountStatus>('account_delete'),
  accountSyncNow: () => invoke<AccountStatus>('account_sync_now'),
  transcriptsList: () => invoke<Transcript[]>('transcripts_list'),
  transcriptDelete: (id: string) => invoke<void>('transcript_delete', { id }),
  transcriptRename: (id: string, title: string) => invoke<Transcript | null>('transcript_rename', { id, title }),
  transcribeFile: (path: string) => invoke<Transcript>('transcribe_file', { path }),
  transcriptSummarize: (id: string) => invoke<Transcript>('transcript_summarize', { id }),
  transcriptDeleteAudio: (id: string) => invoke<Transcript | null>('transcript_delete_audio', { id }),
  transcriptThemName: (id: string, name: string) => invoke<Transcript | null>('transcript_them_name', { id, name }),
  transcriptMarkdown: (id: string) => invoke<string>('transcript_markdown', { id }),
  callAudioInfo: (id: string) => invoke<CallAudio | null>('call_audio_info', { id }),
  /** 16 kHz 16-bit mono samples of the call, both sides mixed. */
  callAudioChunk: (id: string, fromMs: number, ms: number, gains: [number, number]) =>
    invoke<ArrayBuffer>('call_audio_chunk', { id, fromMs, ms, gains }),
  callsAsk: (question: string) =>
    invoke<CallsAnswer>('calls_ask', { question, offsetMin: -new Date().getTimezoneOffset() }),
  calendarStatus: () => invoke<string | null>('calendar_status'),
  calendarConnect: () => invoke<string>('calendar_connect'),
  calendarDisconnect: () => invoke<void>('calendar_disconnect'),
  meetingStart: () => invoke<MeetingStarted>('meeting_start'),
  meetingStop: () => invoke<Transcript>('meeting_stop'),
  meetingActive: () => invoke<boolean>('meeting_active'),
  meetingLive: () => invoke<LiveLines | null>('meeting_live'),
  meetingHearsComputer: () => invoke<boolean>('meeting_hears_computer'),
  saveText: (path: string, text: string) => invoke<void>('save_text', { path, text }),
  localDownload: (id: string) => invoke<void>('local_download', { id }),
  localDelete: (id: string) => invoke<void>('local_delete', { id }),
};

export interface SyncStatus {
  error: string | null;
  /** [label, path] of cloud-drive folders found on this computer. */
  suggestions: [string, string][];
}

export interface AccountStatus {
  /** This build knows its account service; false hides sign-in. */
  configured: boolean;
  email: string | null;
  name: string | null;
  /** When the last sync finished, ms since the epoch (0 = not yet). */
  lastSync: number;
  error: string | null;
  signingIn: boolean;
}

export function onAccountChanged(cb: (s: AccountStatus) => void): Promise<UnlistenFn> {
  if (!inTauri) return Promise.resolve(() => {});
  return listen<AccountStatus>('account:changed', (e) => cb(e.payload));
}

/** The user clicked Add on the pill's offer of a spelling they fixed by hand. */
export function onLearnWord(cb: (word: string) => void): Promise<UnlistenFn> {
  if (!inTauri) return Promise.resolve(() => {});
  return listen<string>('learn:add', (e) => cb(e.payload));
}

/** The main window was closed to the tray (false) or opened again (true). */
export function onMainShown(cb: (shown: boolean) => void): Promise<UnlistenFn> {
  if (!inTauri) return Promise.resolve(() => {});
  return listen<boolean>('main:shown', (e) => cb(e.payload));
}

/** Keys arrived from the account: the masked map, like bootstrap's. */
export function onKeysChanged(cb: (keys: Partial<Record<ProviderId, string>>) => void): Promise<UnlistenFn> {
  if (!inTauri) return Promise.resolve(() => {});
  return listen<Partial<Record<ProviderId, string>>>('keys:changed', (e) => cb(e.payload));
}

export interface Transcript {
  id: string;
  title: string;
  createdAt: number;
  durationMs: number;
  source: 'file' | 'meeting';
  text: string;
  summary: string | null;
  /** A recorded call's lines, who spoke when. Absent for files and older meetings. */
  lines?: CallLine[];
  /** What to call the other side, when renamed from "Them". */
  themName?: string | null;
  /** The folder holding the call's audio, while it's kept. */
  audio?: string | null;
  /** The calendar meeting the call was part of. */
  event?: { title: string; people: string[] } | null;
}

/** AI apps on this computer that can use CommaBird through MCP. */
export interface AiTools {
  apps: { id: string; name: string; installed: boolean; added: boolean }[];
  /** The program they start (with --mcp), for setting one up by hand. */
  command: string;
}

/** An answer from past calls and files, and the excerpts it cites as [n]. */
export interface CallsAnswer {
  text: string;
  sources: CallSource[];
}

export interface CallSource {
  n: number;
  /** The transcript it's from. */
  id: string;
  title: string;
  /** The day, like "Thu, Dec 11". */
  when: string;
  /** The moment in the call it points at. */
  atMs: number | null;
  /** From the call's summary rather than its words. */
  summary: boolean;
  quote: string;
  /** A call or transcribed file, or a dictation from History. */
  kind: 'call' | 'dictation';
}

/** A saved call's recording, as the player needs it. */
export interface CallAudio {
  durationMs: number;
  /** Listening gain for [you, them]. */
  gains: [number, number];
}

export interface CallLine {
  side: 'me' | 'them';
  startMs: number;
  endMs: number;
  text: string;
}

export interface MeetingStarted {
  /** Whether the computer's sound (the other side of a call) is recorded too. */
  them: boolean;
  /** Why only the mic is recorded, when it is. */
  note: string | null;
}

export interface MeetingTick {
  me: number;
  them: number | null;
  secs: number;
}

/** The transcript so far, while a call records. */
export interface LiveLines {
  lines: CallLine[];
  /** Why a part couldn't be transcribed yet (it's tried again at the end). */
  problem: string | null;
}

export interface FilesProgress {
  job: string;
  stage: 'reading' | 'transcribing' | 'waiting' | 'done';
  done: number;
  total: number;
}

export function onFilesProgress(cb: (p: FilesProgress) => void): Promise<UnlistenFn> {
  if (!inTauri) return Promise.resolve(() => {});
  return listen<FilesProgress>('files:progress', (e) => cb(e.payload));
}

/** Levels (0..1) of the mic and the computer's sound, and seconds elapsed, while a call records. */
export function onMeetingTick(cb: (t: MeetingTick) => void): Promise<UnlistenFn> {
  if (!inTauri) return mockCall.onTick(cb);
  return listen<MeetingTick>('meeting:tick', (e) => cb(e.payload));
}

/** The lines so far of the call being recorded, each time one is added. */
export function onMeetingLive(cb: (l: LiveLines) => void): Promise<UnlistenFn> {
  if (!inTauri) return mockCall.onLive(cb);
  return listen<LiveLines>('meeting:live', (e) => cb(e.payload));
}

/** Something to tell the person about the call just finished (parts that couldn't be transcribed). */
export function onMeetingNote(cb: (note: string) => void): Promise<UnlistenFn> {
  if (!inTauri) return Promise.resolve(() => {});
  return listen<string>('meeting:note', (e) => cb(e.payload));
}

/** A call started recording, from any screen (the page or the call card). */
export function onMeetingStarted(cb: (s: MeetingStarted) => void): Promise<UnlistenFn> {
  if (!inTauri) return mockOn('meeting:started', cb);
  return listen<MeetingStarted>('meeting:started', (e) => cb(e.payload));
}

/** The call stopped recording (by hand or because it ended); its last lines are being transcribed. */
export function onMeetingStopping(cb: () => void): Promise<UnlistenFn> {
  if (!inTauri) return mockOn('meeting:stopping', cb);
  return listen('meeting:stopping', () => cb());
}

/** The call's transcript is saved. */
export function onMeetingFinished(cb: (t: Transcript) => void): Promise<UnlistenFn> {
  if (!inTauri) return mockOn('meeting:finished', cb);
  return listen<Transcript>('meeting:finished', (e) => cb(e.payload));
}

/** The call couldn't be saved, and why. */
export function onMeetingFailed(cb: (why: string) => void): Promise<UnlistenFn> {
  if (!inTauri) return mockOn('meeting:failed', cb);
  return listen<string>('meeting:failed', (e) => cb(e.payload));
}

/** A summary is being written for the call just saved (its id). */
export function onMeetingNotes(cb: (id: string) => void): Promise<UnlistenFn> {
  if (!inTauri) return mockOn('meeting:notes', cb);
  return listen<string>('meeting:notes', (e) => cb(e.payload));
}

/** The summary couldn't be written: the call's id and why. */
export function onMeetingNotesFailed(cb: (id: string, why: string) => void): Promise<UnlistenFn> {
  if (!inTauri) return Promise.resolve(() => {});
  return listen<[string, string]>('meeting:notes-failed', (e) => cb(e.payload[0], e.payload[1]));
}

/** A transcript changed behind the page's back (its summary and title arrived). */
export function onTranscriptChanged(cb: (t: Transcript) => void): Promise<UnlistenFn> {
  if (!inTauri) return mockOn('transcript:changed', cb);
  return listen<Transcript>('transcript:changed', (e) => cb(e.payload));
}

export interface Nav {
  page: string;
  /** A transcript to open on the page. */
  open: string | null;
}

/** Another window asks the main one to show a page (the call card's Open). */
export function onNav(cb: (n: Nav) => void): Promise<UnlistenFn> {
  if (!inTauri) return Promise.resolve(() => {});
  return listen<Nav>('nav', (e) => cb(e.payload));
}

/** "Pick a window" ended: the app picked, or null when it was cancelled or timed out. */
export function onPicked(cb: (app: AppInfo | null) => void): Promise<UnlistenFn> {
  if (!inTauri) return mockPicker.on(cb);
  return listen<AppInfo | null>('picker:picked', (e) => cb(e.payload));
}

export function onSyncApplied(cb: (e: { settings: UserSettings; prefs: Prefs }) => void): Promise<UnlistenFn> {
  if (!inTauri) return Promise.resolve(() => {});
  return listen<{ settings: UserSettings; prefs: Prefs }>('sync:applied', (e) => cb(e.payload));
}

/** Whether Apple Intelligence's on-device model can clean up dictations. */
export type AppleAiStatus = 'ready' | 'unsupported' | 'notEligible' | 'turnedOff' | 'downloading' | 'unavailable';

/** Whether Apple's speech engine is ready for a language. */
export type AppleSpeechStatus = 'ready' | 'unsupported' | 'language' | 'needsDownload';

export interface LocalModel {
  id: string;
  size: number;
  downloaded: boolean;
  downloading: boolean;
}

/** The offline cleanup engine (llama.cpp) on this computer. */
export interface LlmStatus {
  supported: boolean;
  engine: boolean;
  running: boolean;
  /** The graphics card's name, "processor", or null before the first cleanup. */
  device: string | null;
}

export interface LocalProgress {
  id: string;
  done: number;
  total: number;
  finished: boolean;
  error: string | null;
}

const mockProgress = new Set<(p: LocalProgress) => void>();
let mockDownloaded = false;

export function onLocalProgress(cb: (p: LocalProgress) => void): Promise<UnlistenFn> {
  if (!inTauri) {
    mockProgress.add(cb);
    return Promise.resolve(() => mockProgress.delete(cb));
  }
  return listen<LocalProgress>('local:progress', (e) => cb(e.payload));
}

/** Browser stand-in so the UI can be previewed and screenshotted without the app. */
const mockAiTools = new Set<string>();

const mockHistory: Dictation[] = [
  {
    id: 'a',
    text: 'Hey team, the Windows build is ready. Can you give it a try?',
    app: 'Slack',
    raw: 'hey team um the windows build is ready can you give it a try',
    createdAt: Date.now() - 1000 * 60 * 4,
    durationMs: 6200,
    words: 13,
    latencyMs: 640,
    hasAudio: true,
  },
  {
    id: 'f',
    text: 'Can you send me the slides before the 3 o’clock meeting?',
    raw: 'can you send me the slides before the three o clock meeting',
    createdAt: Date.now() - 1000 * 60 * 21,
    durationMs: 5400,
    words: 11,
    latencyMs: 490,
    app: 'Outlook',
    hasAudio: true,
  },
  {
    id: 'b',
    text: 'Remind me to send the invoice to Dana on Friday.',
    app: 'Notes',
    raw: 'remind me to send the invoice to dana on thursday no friday',
    createdAt: Date.now() - 1000 * 60 * 52,
    durationMs: 3900,
    words: 10,
    latencyMs: 580,
    hasAudio: true,
  },
  // One example per previous local day. History, search and the chart use the same data.
  ...[
    ['Slack', 'I left comments on the two designs. I like the one with the yellow bird.'],
    ['Notes', 'Pick up basil, fresh lemons and enough pasta for six people.'],
    ['Outlook', 'Hi Morgan, thanks for walking me through the proposal. Would you have time for a quick call on Tuesday afternoon?'],
    ['Notion', 'Compare the recording controls in light and dark mode, then check the smallest window.'],
    ['Slack', 'I’ll be ten minutes late. Please start without me.'],
    ['Visual Studio Code', 'Keep the keyboard focus in the search field until the user presses Escape. Add a test for this behavior.'],
    ['Notes', 'Bring binoculars on the morning walk. We saw a goldfinch near the trailhead last time.'],
    ['Outlook', 'The first draft is ready for review. Could you check the dates and take one more look at the budget before I send it?'],
    ['Slack', 'Which microphone did you use for the demo?'],
    ['Notion', 'For the next session, ask people to find a previous dictation and copy it into a new email.'],
    ['Notes', 'Book a table by the window for Saturday at 7.'],
    ['Slack', 'The link in the calendar invite has changed. I’ve updated the meeting notes and pinned the new link here.'],
    ['Outlook', 'Thanks for the introduction, Sam. I’d love to hear more about the workshop.'],
  ].map(([app, text], i): Dictation => {
    const at = new Date();
    at.setDate(at.getDate() - i - 1);
    const words = text.split(' ').length;
    return {
      id: `m${i}`,
      app,
      text,
      raw: text.toLowerCase().replace(/[,.?]/g, ''),
      createdAt: at.getTime(),
      durationMs: words * 420,
      words,
      latencyMs: 600,
    };
  }),
];
let mockPrefs: Prefs = {
  ...DEFAULT_PREFS,
  // ?ignored starts with a couple of apps on the ignore list.
  ignoredApps: typeof location !== 'undefined' && location.search.includes('ignored')
    ? [
        { app: 'obs64', name: 'OBS Studio', path: 'C:\\Program Files\\obs-studio\\bin\\64bit\\obs64.exe', platform: PLATFORM },
        { app: 'excel', name: 'Excel', path: 'C:\\Program Files\\Microsoft Office\\root\\Office16\\EXCEL.EXE', platform: PLATFORM },
      ]
    : [],
  // ?never starts with call apps the card was told never to ask about.
  neverOfferApps: typeof location !== 'undefined' && location.search.includes('never') ? ['Discord', 'Chrome'] : [],
};
const mockTranscripts: Transcript[] = [
  {
    id: 't1',
    title: 'Weekly sync',
    createdAt: Date.now() - 3600_000,
    durationMs: 31 * 60_000,
    source: 'meeting',
    text: 'You: Okay, let’s get started. Is the beta on track for Friday?\n\nThem: It is. The last two fixes landed this morning.\n\nYou: Great. And pricing stays bring-your-own-key for now?\n\nThem: Yes, we agreed on that last week.',
    summary: null,
    lines: [
      { side: 'me', startMs: 0, endMs: 4200, text: 'Okay, let’s get started. Is the beta on track for Friday?' },
      { side: 'them', startMs: 5000, endMs: 8600, text: 'It is. The last two fixes landed this morning.' },
      { side: 'me', startMs: 9400, endMs: 13000, text: 'Great. And pricing stays bring-your-own-key for now?' },
      { side: 'them', startMs: 13800, endMs: 16500, text: 'Yes, we agreed on that last week.' },
    ],
    audio: 'calls/t1',
    event: { title: 'Weekly sync', people: ['Mara Lopez', 'sam@example.invalid'] },
  },
  {
    id: 't2',
    title: 'Customer interview 3',
    createdAt: Date.now() - 2 * 86400_000,
    durationMs: 18 * 60_000,
    source: 'file',
    text: 'I use it mostly for email…',
    summary: null,
  },
];
const mockCalendar: { email: string | null } = { email: null };

/** Pretend call audio for the browser preview: a hum shaped like talking
 * wherever a line says someone spoke (lower for you, higher for them). */
/** Two seconds of a soft hum for a mock dictation's Play. */
function mockDictationAudio(_id: string): ArrayBuffer {
  const rate = 16_000;
  const out = new Int16Array(rate * 2);
  for (let i = 0; i < out.length; i++) {
    const t = i / rate;
    out[i] = Math.sin(t * 160 * 2 * Math.PI) * (0.5 + 0.5 * Math.sin(t * 4 * 2 * Math.PI)) * 0.1 * 32767;
  }
  return out.buffer;
}

function mockCallAudio(id: string, fromMs: number, ms: number): ArrayBuffer {
  const lines = mockTranscripts.find((x) => x.id === id)?.lines ?? [];
  const rate = 16_000;
  const n = Math.round((ms * rate) / 1000);
  const out = new Int16Array(n);
  for (let i = 0; i < n; i++) {
    const t = fromMs / 1000 + i / rate;
    let v = 0;
    for (const l of lines) {
      if (t * 1000 < l.startMs || t * 1000 >= l.endMs) continue;
      const f = l.side === 'me' ? 140 : 220;
      const syllables = 0.5 + 0.5 * Math.sin(t * 4 * 2 * Math.PI);
      v += (Math.sin(t * f * 2 * Math.PI) + 0.4 * Math.sin(t * f * 4 * 2 * Math.PI)) * 0.12 * syllables;
    }
    out[i] = Math.max(-1, Math.min(1, v)) * 32767;
  }
  return out.buffer;
}
const mockKeys: Partial<Record<ProviderId, string>> = {};
const mockAccount = (): AccountStatus => ({
  configured: location.search.includes('customaccount'),
  email: location.search.includes('signedin') ? 'tester@example.invalid' : null,
  name: location.search.includes('signedin') ? 'Sam Rivera' : null,
  lastSync: location.search.includes('signedin') ? Date.now() - 40_000 : 0,
  error: location.search.includes('accounterror') ? 'Can’t reach your account right now. CommaBird will keep trying.' : null,
  signingIn: false,
});
/**
 * In a plain browser the hotkey plays a pretend dictation, so the first-run
 * practice and Try it boxes can be seen working: hold it to talk, tap it to
 * start and tap again to stop, Esc cancels. Words go into the focused box.
 */
const mockDictation = (() => {
  const bus = new EventTarget();
  let phase: Phase = 'idle';
  let downAt = 0;
  let toggled = false;
  const emit = (p: Phase) => {
    phase = p;
    bus.dispatchEvent(new CustomEvent('phase', { detail: { phase: p, message: null } }));
  };
  const stop = () => {
    const target = document.activeElement;
    const home = target?.id === 'practice';
    const say = home ? 'Let’s meet at four tomorrow.' : 'Hello from CommaBird.';
    const raw = home ? 'um let’s meet at three no four tomorrow' : 'hello from CommaBird';
    emit('processing');
    window.setTimeout(() => {
      const el = document.activeElement;
      if (el === target && el instanceof HTMLTextAreaElement && el.classList.contains('try') && !el.readOnly) {
        const set = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')?.set;
        set?.call(el, `${el.value}${el.value && !el.value.endsWith(' ') ? ' ' : ''}${say} `);
        el.dispatchEvent(new Event('input', { bubbles: true }));
      }
      const entry: Dictation = { id: String(Date.now()), createdAt: Date.now(), durationMs: 2400, text: say, raw, words: say.split(' ').length, latencyMs: 640, app: 'CommaBird' };
      bus.dispatchEvent(new CustomEvent('history', { detail: entry }));
      emit('idle');
    }, 900);
  };
  const self = {
    paused: false,
    on<T>(name: 'phase' | 'history', cb: (e: T) => void): Promise<UnlistenFn> {
      const h = (e: Event) => cb((e as CustomEvent<T>).detail);
      bus.addEventListener(name, h);
      return Promise.resolve(() => bus.removeEventListener(name, h));
    },
    toggle() {
      if (phase === 'idle' || phase === 'error') emit('recording');
      else if (phase === 'recording') stop();
    },
  };
  if (typeof window !== 'undefined' && !inTauri) {
    const isHotkey = (e: KeyboardEvent) => {
      const hk = mockPrefs.hotkey;
      const key = hk.split('+').pop()!;
      if (!hk.includes('+')) return singleKeyName(e.code) === hk;
      const parts = hk.split('+');
      return key === e.code && parts.includes('Ctrl') === e.ctrlKey && parts.includes('Alt') === e.altKey &&
        parts.includes('Super') === e.metaKey && parts.includes('Shift') === e.shiftKey;
    };
    window.addEventListener('keydown', (e) => {
      if (self.paused || e.repeat) return;
      if (e.code === 'Escape' && phase === 'recording') {
        emit('idle');
        return;
      }
      if (!isHotkey(e)) return;
      if (phase === 'idle' || phase === 'error') {
        downAt = Date.now();
        toggled = false;
        emit('recording');
      } else if (phase === 'recording' && toggled) stop();
    });
    window.addEventListener('keyup', (e) => {
      if (self.paused || phase !== 'recording' || !downAt) return;
      const hk = mockPrefs.hotkey;
      const released = hk.includes('+') ? hk.split('+').pop() === e.code : singleKeyName(e.code) === hk;
      if (!released) return;
      if (Date.now() - downAt < 380) toggled = true;
      else stop();
      downAt = 0;
    });
  }
  return self;
})();

/** Made-up app icons for the browser preview: a rounded tile with a glyph. */
function mockIcon(from: string, to: string, glyph: string): string {
  const svg = `<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 64 64'><defs><linearGradient id='g' x1='0' y1='0' x2='1' y2='1'><stop offset='0' stop-color='${from}'/><stop offset='1' stop-color='${to}'/></linearGradient></defs><rect x='4' y='4' width='56' height='56' rx='14' fill='url(#g)'/><text x='32' y='42' font-family='Segoe UI, Helvetica, Arial' font-size='26' font-weight='700' text-anchor='middle' fill='white'>${glyph}</text></svg>`;
  return `data:image/svg+xml,${encodeURIComponent(svg)}`;
}
const mockApps: AppInfo[] = [
  ['photoshop', 'Photoshop', '#0b2c4a', '#31a8ff', 'Ps'],
  ['slack', 'Slack', '#4a154b', '#e01e5a', 'S'],
  ['code', 'Visual Studio Code', '#0065a9', '#2fa8f2', '{ }'],
  ['spotify', 'Spotify', '#0e7a3a', '#1ed760', '♪'],
  ['zoom', 'Zoom Workplace', '#0b5cff', '#5b8cff', 'Z'],
  ['notion', 'Notion', '#222', '#555', 'N'],
  ['windowsterminal', 'Windows Terminal', '#1b1b1b', '#3a3a3a', '>_'],
  ['figma', 'Figma', '#a259ff', '#f24e1e', 'F'],
  ['obs64', 'OBS Studio', '#302e31', '#6c6a6e', '●'],
  ['msedge', 'Microsoft Edge', '#0c59a4', '#35c1f1', 'e'],
  ['excel', 'Excel', '#185c37', '#21a366', 'X'],
  ['discord', 'Discord', '#4752c4', '#7984f5', 'D'],
].map(([app, name, a, b, g]) => ({ app, name, path: `C:\\Program Files\\${name}\\${app}.exe`, platform: PLATFORM, icon: mockIcon(a, b, g) }));
/** In a plain browser, "pick a window" picks Photoshop after a moment. */
/** Events between the pretend backend and the page, in a plain browser. */
const mockSubs = new Map<string, Set<(p: never) => void>>();
function mockOn<T>(name: string, cb: (p: T) => void): Promise<UnlistenFn> {
  const subs = mockSubs.get(name) ?? new Set();
  mockSubs.set(name, subs);
  subs.add(cb as (p: never) => void);
  return Promise.resolve(() => subs.delete(cb as (p: never) => void));
}
function mockEmit<T>(name: string, payload?: T) {
  mockSubs.get(name)?.forEach((cb) => (cb as (p: T | undefined) => void)(payload));
}

/**
 * In a plain browser "Record a call" plays a pretend call: the meters move
 * and the sample transcript's lines arrive one by one, as they would live.
 */
const mockCall = (() => {
  const live = new Set<(l: LiveLines) => void>();
  const ticks = new Set<(t: MeetingTick) => void>();
  let timer: ReturnType<typeof setInterval> | null = null;
  let at = 0;
  const said = [
    ...(mockTranscripts[0].lines ?? []),
    { side: 'me' as const, startMs: 17200, endMs: 21000, text: 'Perfect. Then let’s talk about the launch post next.' },
    { side: 'them' as const, startMs: 21800, endMs: 26400, text: 'Sure. I drafted it yesterday, I’ll share the doc after this.' },
  ];
  const lines = () => said.filter((l) => l.endMs + 2500 <= at);
  return {
    get active() { return timer !== null; },
    get transcript() { return timer === null ? null : { lines: lines(), problem: null }; },
    start() {
      if (timer !== null) return;
      at = 0;
      live.forEach((cb) => cb({ lines: [], problem: null }));
      timer = setInterval(() => {
        at += 500;
        const talking = said.find((l) => l.startMs <= at && at < l.endMs);
        const wave = 0.02 + Math.abs(Math.sin(at / 170)) * 0.06;
        ticks.forEach((cb) =>
          cb({ me: talking?.side === 'me' ? wave : 0.002, them: talking?.side === 'them' ? wave : 0.0005, secs: Math.floor(at / 1000) }),
        );
        const current = lines();
        live.forEach((cb) => cb({ lines: current, problem: null }));
      }, 500);
    },
    stop() {
      if (timer) clearInterval(timer);
      timer = null;
    },
    onLive(cb: (l: LiveLines) => void): Promise<UnlistenFn> {
      live.add(cb);
      return Promise.resolve(() => live.delete(cb));
    },
    onTick(cb: (t: MeetingTick) => void): Promise<UnlistenFn> {
      ticks.add(cb);
      return Promise.resolve(() => ticks.delete(cb));
    },
  };
})();

const mockPicker = (() => {
  const subs = new Set<(a: AppInfo | null) => void>();
  let timer = 0;
  return {
    on(cb: (a: AppInfo | null) => void): Promise<UnlistenFn> {
      subs.add(cb);
      return Promise.resolve(() => subs.delete(cb));
    },
    start() {
      window.clearTimeout(timer);
      if (location.search.includes('picking')) return;
      timer = window.setTimeout(() => subs.forEach((cb) => cb(mockApps[0])), 2400);
    },
    cancel() {
      window.clearTimeout(timer);
    },
  };
})();

const mock: typeof real = {
  bootstrap: async () => ({
    chunkApis: ['openai', 'deepgram'],
    settings: null,
    prefs: mockPrefs,
    onboarded: !location.search.includes('onboarding'),
    keys: mockKeys,
    mics: ['Microphone (Realtek Audio)', 'Headset (Jabra Evolve2 65)', 'Microphone (Logitech BRIO)'],
    defaultMic: 'Microphone (Realtek Audio)',
    history: location.search.includes('empty') ? [] : location.search.includes('failed')
      ? mockHistory.map(e => e.id === 'f' ? { ...e, text: '', words: 0, latencyMs: undefined, error: 'Groq didn’t answer in time. Check your connection.' } : e)
      : mockHistory,
    version: '0.21.2',
    hotkeyError: null,
  }),
  saveSettings: async (_s, _c, prefs) => {
    mockPrefs = prefs;
  },
  setOnboarded: async () => {},
  prepareVoiceDetector: async () => {},
  saveKey: async () => { throw new Error('Keys are disabled in the browser demo.'); },
  deleteKey: async (provider) => {
    delete mockKeys[provider];
  },
  testKey: async () => {
    await new Promise((r) => setTimeout(r, 500));
  },
  toggleDictation: async () => mockDictation.toggle(),
  pauseHotkey: async (paused) => {
    mockDictation.paused = paused;
  },
  windowKey: async () => {},
  // ?clash pretends a few apps that share hotkeys are on this computer.
  presentApps: async () =>
    location.search.includes('clash') ? (isMac ? ['chatgpt', 'raycast', 'finder'] : ['explorer', 'powertoys.powerlauncher', 'chatgpt', 'virtualboxvm']) : [],
  runningApps: async () => {
    await new Promise((r) => setTimeout(r, 200));
    return mockApps;
  },
  appIcons: async (apps) => Object.fromEntries(apps.flatMap((a) => mockApps.filter((m) => m.app === a.app && m.icon).map((m) => [m.app, m.icon!]))),
  pickWindowStart: async () => mockPicker.start(),
  pickWindowCancel: async () => mockPicker.cancel(),
  listMics: async () => ({
    devices: ['Microphone (Realtek Audio)', 'Headset (Jabra Evolve2 65)', 'Microphone (Logitech BRIO)'],
    default: 'Microphone (Realtek Audio)',
  }),
  micTestStart: async () => {},
  micTestStop: async () => {},
  copyText: async (t) => navigator.clipboard?.writeText(t),
  reviewDiagnostics: async () => ({
    report: {
      platform: PLATFORM,
      version: '0.21.2',
      events: location.search.includes('empty') ? [] : [
        'Dictation started', 'Natural style', 'On-device cleanup selected', 'Cleanup applied',
        'Field or selection changed', 'Saved to History', 'Destination changed',
      ],
    },
  }),
  historyDelete: async () => {},
  historyClear: async () => {},
  historyUpdate: async () => {},
  dictationAudio: async (id: string) => mockDictationAudio(id),
  aiToolsStatus: async (): Promise<AiTools> => ({
    apps: [
      { id: 'claude', name: 'Claude', installed: true, added: mockAiTools.has('claude') },
      { id: 'cursor', name: 'Cursor', installed: !location.search.includes('nocursor'), added: mockAiTools.has('cursor') },
    ],
    command: 'C:\\Users\\you\\AppData\\Local\\CommaBird Source\\commabird-source.exe',
  }),
  aiToolsSet: async (id: string, remove: boolean) => {
    await new Promise((r) => setTimeout(r, 400));
    if (remove) mockAiTools.delete(id);
    else mockAiTools.add(id);
  },
  dictationRetry: async (id: string) => {
    await new Promise((r) => setTimeout(r, 900));
    const e = mockHistory.find((x) => x.id === id);
    if (!e) throw new Error('That dictation is gone from History.');
    const text = e.raw || 'Tried again: the words came through this time.';
    return { ...e, text, error: undefined, words: text.split(/\s+/).length, latencyMs: 900 };
  },
  accessibilityGranted: async () => !location.search.includes('noax'),
  openAccessibilitySettings: async () => {},
  systemAudioPermission: async (): Promise<SystemAudioPermission> =>
    location.search.includes('sysaudiono') ? 'denied' : location.search.includes('sysaudio') ? 'unknown' : 'granted',
  requestSystemAudio: async () => {},
  appleAiStatus: async (): Promise<AppleAiStatus> => (location.search.includes('aioff') ? 'turnedOff' : 'ready'),
  openAppleIntelligenceSettings: async () => {},
  appleSpeechStatus: async (_language: string): Promise<AppleSpeechStatus> => (location.search.includes('sadl') ? 'needsDownload' : 'ready'),
  appleSpeechPrepare: async (_language: string) => true,
  localModels: async () => [
    { id: 'parakeet-en', size: 731_357_568, downloaded: mockDownloaded || location.search.includes('offline'), downloading: false },
    { id: 'parakeet-v3', size: 739_508_576, downloaded: false, downloading: false },
    { id: 'small.en', size: 190_098_681, downloaded: false, downloading: false },
    { id: 'base.en', size: 147_964_211, downloaded: false, downloading: false },
    { id: 'large-v3-turbo', size: 574_041_195, downloaded: false, downloading: false },
    { id: 'qwen3.5-2b', size: 1_280_835_840, downloaded: location.search.includes('llm'), downloading: false },
    { id: 'gemma-4-e4b', size: 4_590_807_392, downloaded: false, downloading: false },
  ],
  llmStatus: async (): Promise<LlmStatus> => ({ supported: true, engine: location.search.includes('llm'), running: false, device: location.search.includes('llm') ? 'NVIDIA GeForce RTX 4080' : null }),
  localDownload: async (id: string) => {
    // Pretend to download, so the browser preview shows the progress.
    const total = 190_098_681;
    for (let i = 1; i <= 20; i++) {
      await new Promise((r) => setTimeout(r, location.search.includes('slowdl') ? 100000 : 120));
      const finished = i === 20;
      if (finished) mockDownloaded = true;
      mockProgress.forEach((cb) => cb({ id, done: (total * i) / 20, total, finished, error: null }));
    }
  },
  syncStatus: async () => ({ error: null, suggestions: [['OneDrive', 'C:\\Users\\you\\OneDrive'], ['Google Drive', 'G:\\My Drive']] }),
  syncNow: async () => null,
  accountStatus: async () => mockAccount(),
  accountSignIn: async () => {
    await new Promise((r) => setTimeout(r, 1500));
    return { ...mockAccount(), email: 'tester@example.invalid', name: 'Sam Rivera', lastSync: Date.now() };
  },
  accountCancelSignIn: async () => {},
  accountSignOut: async () => ({ ...mockAccount(), email: null, name: null, lastSync: 0 }),
  accountDelete: async () => ({ ...mockAccount(), email: null, name: null, lastSync: 0 }),
  accountSyncNow: async () => ({ ...mockAccount(), lastSync: Date.now() }),
  transcriptsList: async () => mockTranscripts,
  transcriptDelete: async () => {},
  transcriptRename: async () => null,
  transcribeFile: async () => mockTranscripts[0],
  transcriptSummarize: async () => ({ ...mockTranscripts[0], summary: 'Weekly sync on the launch.\n\n## Key points\n- Beta ships Friday\n- Pricing stays BYO key\n\n## Action items\n- Alex will write the changelog' }),
  transcriptDeleteAudio: async () => ({ ...mockTranscripts[0], audio: null }),
  transcriptThemName: async (_id: string, name: string) => ({ ...mockTranscripts[0], themName: name || null }),
  transcriptMarkdown: async () => '# Weekly sync\n',
  callAudioInfo: async (id: string) => {
    const t = mockTranscripts.find((x) => x.id === id);
    if (!t?.audio || !t.lines?.length) return null;
    return { durationMs: t.lines[t.lines.length - 1].endMs + 1500, gains: [1, 1] };
  },
  callAudioChunk: async (id: string, fromMs: number, ms: number) => mockCallAudio(id, fromMs, ms),
  calendarStatus: async () => mockCalendar.email,
  calendarConnect: async () => {
    await new Promise((r) => setTimeout(r, 1200));
    mockCalendar.email = 'tester@example.invalid';
    return mockCalendar.email;
  },
  calendarDisconnect: async () => {
    mockCalendar.email = null;
  },
  callsAsk: async (question: string) => {
    await new Promise((r) => setTimeout(r, 1400));
    if (/weather|lunch/i.test(question)) return { text: 'Nothing you’ve said or recorded says.', sources: [] };
    const when = new Date(mockTranscripts[0].createdAt).toLocaleDateString(undefined, {
      weekday: 'short',
      month: 'short',
      day: 'numeric',
    });
    return {
      text: 'Pricing stays bring-your-own-key for now. They said you agreed on that last week [1][2].\n\n- The beta is on track for Friday [3]\n- You told Sam the launch moved to Thursday [4]',
      sources: [
        { n: 1, id: 't1', title: 'Weekly sync', when, atMs: 9400, summary: false, quote: 'Great. And pricing stays bring-your-own-key for now?', kind: 'call' },
        { n: 2, id: 't1', title: 'Weekly sync', when, atMs: 13800, summary: false, quote: 'Yes, we agreed on that last week.', kind: 'call' },
        { n: 3, id: 't1', title: 'Weekly sync', when, atMs: 5000, summary: false, quote: 'It is. The last two fixes landed this morning.', kind: 'call' },
        { n: 4, id: mockHistory[0]?.id ?? 'a', title: `Dictated into ${mockHistory[0]?.app ?? 'Slack'}`, when: 'Today, 9:12 AM', atMs: null, summary: false, quote: mockHistory[0]?.text.slice(0, 120) ?? '', kind: 'dictation' },
      ],
    };
  },
  meetingStart: async () => {
    mockCall.start();
    const started = { them: true, note: null };
    mockEmit('meeting:started', started);
    return started;
  },
  meetingStop: async () => {
    mockCall.stop();
    mockEmit('meeting:stopping');
    await new Promise((r) => setTimeout(r, 1200));
    // A new call each time, named and summarized a moment after it's saved.
    const t: Transcript = { ...mockTranscripts[0], id: `call-${Date.now()}`, title: 'Team call', summary: null, createdAt: Date.now() };
    mockEmit('meeting:finished', t);
    mockEmit('meeting:notes', t.id);
    setTimeout(() => {
      mockEmit('transcript:changed', {
        ...t,
        title: 'Launch post and beta date',
        summary: 'Quick check-in on the launch.\n\n## Key points\n- Beta ships Friday\n- The launch post is drafted\n\n## Action items\n- Them: share the launch post doc',
      });
    }, 2200);
    return t;
  },
  meetingActive: async () => mockCall.active,
  meetingLive: async () => mockCall.transcript,
  meetingHearsComputer: async () => true,
  saveText: async () => {},
  localDelete: async () => {},
};

export const api = inTauri ? real : mock;

export function onPhase(cb: (e: PhaseEvent) => void): Promise<UnlistenFn> {
  if (!inTauri) return mockDictation.on('phase', cb);
  return listen<PhaseEvent>('dictation', (e) => cb(e.payload));
}

/** Live microphone level (0..1) while a mic test is running. */
export function onMicLevel(cb: (level: number) => void): Promise<UnlistenFn> {
  if (!inTauri) {
    const id = window.setInterval(() => cb(Math.max(0, Math.sin(Date.now() / 260) * 0.6 + Math.random() * 0.3)), 60);
    return Promise.resolve(() => window.clearInterval(id));
  }
  return listen<number>('mic:level', (e) => cb(e.payload));
}

export function onHistory(cb: (e: Dictation) => void): Promise<UnlistenFn> {
  if (!inTauri) return mockDictation.on('history', cb);
  return listen<Dictation>('history', (e) => cb(e.payload));
}

export const SINGLE_KEY_LABELS: Record<string, string> = {
  LeftCtrl: isMac ? 'Left Control' : 'Left Ctrl',
  RightCtrl: isMac ? 'Right Control' : 'Right Ctrl',
  LeftAlt: isMac ? 'Left Option' : 'Left Alt',
  RightAlt: isMac ? 'Right Option' : 'Right Alt',
  LeftShift: 'Left Shift',
  RightShift: 'Right Shift',
  LeftWin: isMac ? 'Left ⌘' : isLinux ? 'Left Super' : 'Left Win',
  RightWin: isMac ? 'Right ⌘' : isLinux ? 'Right Super' : 'Right Win',
  Fn: 'Fn',
  Dictation: '🎤 Mic key',
  CapsLock: 'Caps Lock',
  ScrollLock: 'Scroll Lock',
  NumLock: 'Num Lock',
  PrintScreen: 'Print Screen',
  PageUp: 'Page Up',
  PageDown: 'Page Down',
  ArrowLeft: '←',
  ArrowRight: '→',
  ArrowUp: '↑',
  ArrowDown: '↓',
  ContextMenu: 'Menu',
  Backquote: '`',
  Minus: '-',
  Equal: '=',
  BracketLeft: '[',
  BracketRight: ']',
  Backslash: '\\',
  Semicolon: ';',
  Quote: "'",
  Comma: ',',
  Period: '.',
  Slash: '/',
};

const MODIFIER_NAMES: Record<string, string> = {
  ControlLeft: 'LeftCtrl',
  ControlRight: 'RightCtrl',
  AltLeft: 'LeftAlt',
  AltRight: 'RightAlt',
  ShiftLeft: 'LeftShift',
  ShiftRight: 'RightShift',
  MetaLeft: 'LeftWin',
  MetaRight: 'RightWin',
};

/** Any key can be the hotkey on its own except Esc, which cancels. */
export function singleKeyName(code: string): string | null {
  if (!code || code === 'Escape' || code === 'Unidentified') return null;
  return MODIFIER_NAMES[code] ?? code;
}

/** Keys you type with: using one alone means CommaBird takes it over. */
export function isTypingKey(name: string): boolean {
  return /^(Key[A-Z]|Digit\d|Numpad\d|Space|Enter|Tab|Backspace|Backquote|Minus|Equal|Bracket(Left|Right)|Backslash|Semicolon|Quote|Comma|Period|Slash)$/.test(name);
}

/** "Ctrl+Shift+Space" -> ["Ctrl", "Shift", "Space"] with friendly names. */
export function hotkeyParts(accel: string): string[] {
  return accel.split('+').map((p) => {
    if (p === 'Super') return isMac ? '⌘' : isLinux ? 'Super' : 'Win';
    if (isMac && p === 'Alt') return '⌥ Option';
    if (isMac && p === 'Ctrl') return '⌃ Control';
    if (SINGLE_KEY_LABELS[p]) return SINGLE_KEY_LABELS[p];
    if (p.startsWith('Key')) return p.slice(3);
    if (p.startsWith('Digit')) return p.slice(5);
    if (p === 'Backquote') return '`';
    return p;
  });
}

/**
 * Whether the keyboard is laid out like a US one. Most other layouts use
 * Right Alt as AltGr to type characters like @ and €. Null when the system
 * won't say (macOS, older webviews).
 */
export async function usLikeKeyboard(): Promise<boolean | null> {
  try {
    const kb = (navigator as Navigator & { keyboard?: { getLayoutMap(): Promise<Map<string, string>> } }).keyboard;
    if (!kb?.getLayoutMap) return null;
    const map = await kb.getLayoutMap();
    if (!map.size) return null;
    const us: Record<string, string> = { KeyQ: 'q', KeyW: 'w', KeyY: 'y', KeyZ: 'z', KeyA: 'a', KeyM: 'm', Semicolon: ';', Quote: "'", BracketLeft: '[', Backslash: '\\', Digit2: '2' };
    return Object.entries(us).every(([code, key]) => map.get(code) === key);
  } catch {
    return null;
  }
}
