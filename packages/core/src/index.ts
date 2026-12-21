export * from './providers';
export * from './config';
export * from './keys';

export interface HistoryEntry {
  id: string;
  text: string;
  raw: string;
  createdAt: number;
  durationMs: number;
  words: number;
  /** Time from "stop" to text ready, when recorded. */
  latencyMs?: number;
  /** The app the text went into, when known. */
  app?: string;
  error?: string;
}

/** Typing at ~40 wpm vs speaking at ~150 wpm. */
export function minutesSaved(words: number): number {
  return words / 40 - words / 150;
}
