import { PROVIDERS, type ProviderId } from './providers';

export type KeyCheck = { ok: true } | { ok: false; message: string };

/**
 * Cheap, read-only request that proves a key works without spending money.
 * Runs in JS (fetch) so the app can validate before handing the key to Rust.
 */
export async function testApiKey(id: ProviderId, key: string, baseUrl?: string): Promise<KeyCheck> {
  const p = PROVIDERS[id];
  const url = baseUrl ?? p.baseUrl;
  const trimmed = key.trim();
  if (!trimmed && id !== 'custom') return { ok: false, message: 'Paste a key first.' };
  try {
    let res: Response;
    if (p.api === 'gemini') {
      res = await fetch(`${url}/models?key=${encodeURIComponent(trimmed)}`);
    } else if (p.api === 'deepgram') {
      res = await fetch(`${url}/projects`, { headers: { Authorization: `Token ${trimmed}` } });
    } else {
      res = await fetch(`${url}/models`, {
        headers: trimmed ? { Authorization: `Bearer ${trimmed}` } : {},
      });
    }
    if (res.ok) return { ok: true };
    if (res.status === 401 || res.status === 403) {
      return { ok: false, message: `${p.name} rejected this key.` };
    }
    return { ok: false, message: `${p.name} answered ${res.status}. Try again in a moment.` };
  } catch {
    return { ok: false, message: `Couldn't reach ${p.name}. Check your connection.` };
  }
}

export function maskKey(key: string): string {
  if (key.length <= 8) return '••••';
  return `${key.slice(0, 4)}••••${key.slice(-4)}`;
}
