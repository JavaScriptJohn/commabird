// Plays a kept dictation back in History. One at a time: starting another
// stops the one playing. Samples come from the app as 16 kHz mono 16-bit
// (dictation_audio) and play through Web Audio, the same way calls do, so
// every webview behaves alike.

import { api } from './api';

const RATE = 16_000;

let ctx: AudioContext | null = null;
let source: AudioBufferSourceNode | null = null;
let playing: string | null = null;
let loading: string | null = null;
const subs = new Set<() => void>();

function emit(): void {
  subs.forEach((cb) => cb());
}

/** The dictation playing (or about to), if any. */
export function dictationPlaying(): string | null {
  return playing ?? loading;
}

export function onDictationPlayer(cb: () => void): () => void {
  subs.add(cb);
  return () => {
    subs.delete(cb);
  };
}

export function stopDictation(): void {
  loading = null;
  if (source) {
    source.onended = null;
    try {
      source.stop();
    } catch {
      // never started
    }
    source.disconnect();
    source = null;
  }
  playing = null;
  emit();
}

function context(): AudioContext {
  if (ctx) return ctx;
  const AC: typeof AudioContext | undefined =
    window.AudioContext ?? (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
  if (!AC) throw new Error('This computer can’t play audio here.');
  try {
    ctx = new AC({ sampleRate: RATE, latencyHint: 'playback' });
  } catch {
    ctx = new AC();
  }
  return ctx;
}

/** A playable buffer. Older WebKit refuses rates under 22.05 kHz: then each sample plays three times at 48 kHz. */
function buffer(c: AudioContext, pcm: Int16Array): AudioBuffer {
  try {
    const b = c.createBuffer(1, pcm.length, RATE);
    const ch = b.getChannelData(0);
    for (let i = 0; i < pcm.length; i++) ch[i] = pcm[i] / 32768;
    return b;
  } catch {
    const b = c.createBuffer(1, pcm.length * 3, RATE * 3);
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

/** Plays a dictation, or stops it if it's the one playing. */
export async function toggleDictation(id: string): Promise<void> {
  if (dictationPlaying() === id) {
    stopDictation();
    return;
  }
  stopDictation();
  loading = id;
  emit();
  try {
    const c = context();
    if (c.state === 'suspended') await c.resume();
    const bytes = await api.dictationAudio(id);
    if (loading !== id) return; // stopped or another started meanwhile
    const pcm = new Int16Array(bytes, 0, Math.floor(bytes.byteLength / 2));
    const s = c.createBufferSource();
    s.buffer = buffer(c, pcm);
    s.connect(c.destination);
    s.onended = () => {
      if (source === s) stopDictation();
    };
    s.start();
    source = s;
    playing = id;
    loading = null;
    emit();
  } catch (e) {
    if (loading === id) {
      loading = null;
      emit();
    }
    throw e;
  }
}
