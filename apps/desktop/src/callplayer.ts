// Plays a saved call back: both sides mixed, from any moment, so a click on
// a transcript line plays what was said there.
//
// The recording is asked for a few seconds at a time (call_audio_chunk) and
// each piece is queued on a Web Audio clock right after the one before it,
// so an hour-long call never sits in memory and every webview (WebView2,
// WKWebView, WebKitGTK) plays it the same way, with no media codecs involved.

import { api, type CallAudio } from './api';

/** The recording's rate (16 kHz mono, as calls are saved). */
const RATE = 16_000;
/** The first piece after a seek is short so playing starts at once... */
const FIRST_MS = 3_000;
/** ...the rest are longer. */
const CHUNK_MS = 15_000;
/** The next piece is asked for once less than this much is queued. */
const AHEAD_S = 8;

/** A piece queued on the audio clock: the call from `fromMs`, for `ms`, starting at clock time `at`. */
interface Queued {
  at: number;
  fromMs: number;
  ms: number;
  source: AudioBufferSourceNode;
}

/** The one call playing; starting another pauses it. */
let current: CallPlayer | null = null;

export class CallPlayer {
  readonly id: string;
  info: CallAudio | null = null;
  /** Why the recording can't be played, when it can't. */
  error: string | null = null;
  playing = false;
  /** Played at least once (until then no line shows as playing). */
  started = false;
  /** Waiting for the recording to be read (just started, or a seek). */
  loading = false;
  private ctx: AudioContext | null = null;
  private infoP: Promise<CallAudio | null>;
  /** Where the call is while paused. */
  private pausedMs = 0;
  /** Where the next piece starts in the call, and when it plays on the clock. */
  private nextMs = 0;
  private nextAt = 0;
  private queued: Queued[] = [];
  /** Bumped on every seek, pause and stop, so pieces asked for earlier are dropped. */
  private gen = 0;
  private asking = false;
  private timer = 0;
  private subs = new Set<() => void>();

  constructor(id: string) {
    this.id = id;
    this.infoP = api
      .callAudioInfo(id)
      .then((info) => {
        this.info = info;
        if (!info) this.error = 'The recording of this call was deleted.';
        this.emit();
        return info;
      })
      .catch((e) => {
        this.error = String(e);
        this.emit();
        return null;
      });
  }

  get durationMs(): number {
    return this.info?.durationMs ?? 0;
  }

  /** Where in the call playback is now, in ms. */
  position(): number {
    if (!this.playing || !this.ctx) return this.pausedMs;
    const now = this.ctx.currentTime;
    for (const q of this.queued) {
      if (now >= q.at && now < q.at + q.ms / 1000) return q.fromMs + (now - q.at) * 1000;
    }
    const first = this.queued[0];
    if (first && now < first.at) return first.fromMs;
    // Between pieces (the next is still being read) or nothing queued yet.
    const last = this.queued[this.queued.length - 1];
    return last ? last.fromMs + last.ms : this.pausedMs;
  }

  subscribe(cb: () => void): () => void {
    this.subs.add(cb);
    return () => this.subs.delete(cb);
  }

  /** Plays from `ms` (from where it is when left out). Call it from a click:
   * browsers only let sound start from one. */
  play(ms?: number): void {
    if (current && current !== this) current.pause();
    current = this;
    this.started = true;
    const ctx = this.context();
    if (!ctx) return;
    // Resume inside the click, before anything is awaited.
    void ctx.resume().catch(() => {});
    let from = ms ?? this.position();
    if (this.info && from >= this.durationMs - 50) from = 0;
    this.halt();
    this.pausedMs = Math.max(0, from);
    this.playing = true;
    this.loading = true;
    this.nextMs = this.pausedMs;
    this.nextAt = ctx.currentTime + 0.05;
    this.emit();
    void this.infoP.then((info) => {
      if (!info) {
        this.playing = false;
        this.loading = false;
        this.emit();
        return;
      }
      this.pump();
    });
    window.clearInterval(this.timer);
    this.timer = window.setInterval(() => this.tick(), 200);
  }

  pause(): void {
    if (!this.playing) return;
    this.pausedMs = this.position();
    this.halt();
    this.playing = false;
    this.loading = false;
    window.clearInterval(this.timer);
    this.emit();
  }

  toggle(): void {
    if (this.playing) this.pause();
    else this.play();
  }

  /** Moves to `ms`, playing on from there if it was playing. */
  seek(ms: number): void {
    const to = Math.max(0, Math.min(ms, this.durationMs || ms));
    if (this.playing) this.play(to);
    else {
      this.pausedMs = to;
      this.emit();
    }
  }

  /** Stops for good (the call was closed or its recording deleted). */
  destroy(): void {
    this.pause();
    this.halt();
    window.clearInterval(this.timer);
    if (current === this) current = null;
    void this.ctx?.close().catch(() => {});
    this.ctx = null;
    this.subs.clear();
  }

  private context(): AudioContext | null {
    if (this.ctx) return this.ctx;
    const AC: typeof AudioContext | undefined =
      window.AudioContext ?? (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
    if (!AC) {
      this.error = 'This computer can’t play audio here.';
      this.emit();
      return null;
    }
    // At the recording's own rate where allowed: nothing to resample per piece.
    try {
      this.ctx = new AC({ sampleRate: RATE, latencyHint: 'playback' });
    } catch {
      this.ctx = new AC();
    }
    return this.ctx;
  }

  /** Stops every queued piece and forgets pieces still being read. */
  private halt(): void {
    this.gen++;
    this.asking = false;
    for (const q of this.queued) {
      q.source.onended = null;
      try {
        q.source.stop();
      } catch {
        // never started
      }
      q.source.disconnect();
    }
    this.queued = [];
  }

  private tick(): void {
    if (!this.playing || !this.ctx) return;
    const now = this.ctx.currentTime;
    // Let go of pieces that have played.
    this.queued = this.queued.filter((q) => q.at + q.ms / 1000 > now - 0.5);
    if (this.nextMs >= this.durationMs && this.queued.every((q) => q.at + q.ms / 1000 <= now)) {
      // The end of the call.
      this.halt();
      this.playing = false;
      this.loading = false;
      this.pausedMs = this.durationMs;
      window.clearInterval(this.timer);
    } else {
      this.pump();
    }
    this.emit();
  }

  /** Asks for the next piece when the queue runs short. */
  private pump(): void {
    const ctx = this.ctx;
    if (!ctx || !this.playing || this.asking || this.nextMs >= this.durationMs) return;
    if (this.nextAt - ctx.currentTime > AHEAD_S) return;
    const gen = this.gen;
    const fromMs = this.nextMs;
    const ms = Math.min(this.queued.length ? CHUNK_MS : FIRST_MS, this.durationMs - fromMs);
    this.asking = true;
    api
      .callAudioChunk(this.id, Math.round(fromMs), Math.round(ms), this.info!.gains)
      .then((bytes) => {
        if (gen !== this.gen || !this.ctx) return;
        this.asking = false;
        const pcm = new Int16Array(bytes);
        if (pcm.length === 0) {
          this.nextMs = this.durationMs;
          return;
        }
        const buf = this.buffer(this.ctx, pcm);
        const source = this.ctx.createBufferSource();
        source.buffer = buf;
        source.connect(this.ctx.destination);
        // Right after the piece before; later if this one came late (the
        // position follows the clock either way).
        const at = Math.max(this.nextAt, this.ctx.currentTime + 0.02);
        source.start(at);
        const got = (pcm.length / RATE) * 1000;
        this.queued.push({ at, fromMs, ms: got, source });
        this.nextMs = fromMs + got;
        this.nextAt = at + got / 1000;
        if (this.loading) {
          this.loading = false;
          this.emit();
        }
        this.pump();
      })
      .catch((e) => {
        if (gen !== this.gen) return;
        this.asking = false;
        this.error = String(e);
        this.pause();
      });
  }

  /** A playable buffer of 16 kHz samples. Older WebKit refuses buffers
   * under 22.05 kHz: those get each sample three times, at 48 kHz. */
  private buffer(ctx: AudioContext, pcm: Int16Array): AudioBuffer {
    try {
      const b = ctx.createBuffer(1, pcm.length, RATE);
      const ch = b.getChannelData(0);
      for (let i = 0; i < pcm.length; i++) ch[i] = pcm[i] / 32768;
      return b;
    } catch {
      const b = ctx.createBuffer(1, pcm.length * 3, RATE * 3);
      const ch = b.getChannelData(0);
      for (let i = 0; i < pcm.length; i++) {
        const v = pcm[i] / 32768;
        ch[i * 3] = v;
        ch[i * 3 + 1] = v;
        ch[i * 3 + 2] = v;
      }
      return b;
    }
  }

  private emit(): void {
    this.subs.forEach((cb) => cb());
  }
}
