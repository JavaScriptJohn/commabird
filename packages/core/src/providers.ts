/**
 * Provider catalog for the CommaBird desktop app. The Rust side reads the resolved
 * config JSON that the settings window writes, and synced settings carry these
 * ids between computers, so ids and fields here are a contract: rename with care.
 */

export type ProviderId = 'groq' | 'openai' | 'deepgram' | 'gemini' | 'openrouter' | 'custom' | 'local' | 'apple';

/** How we talk to the provider over HTTP. */
export type ApiStyle = 'openai' | 'deepgram' | 'gemini' | 'local' | 'apple';

export interface ModelOption {
  id: string;
  label: string;
  note?: string;
}

export interface Provider {
  id: ProviderId;
  name: string;
  tagline: string;
  /** Name and tagline in the speech-to-text list, when they differ. */
  sttName?: string;
  sttTagline?: string;
  api: ApiStyle;
  baseUrl: string;
  keyUrl: string;
  keyPrefixHint?: string;
  /** Speech-to-text models, empty when the provider can't transcribe. */
  sttModels: ModelOption[];
  /** Text models used for the cleanup pass, empty when not offered. */
  cleanupModels: ModelOption[];
  /** Approximate USD per minute of audio for the default STT model. */
  approxCostPerMin?: number;
  /** Brand-neutral accent used in the UI chips. */
  hue: string;
}

export const PROVIDERS: Record<ProviderId, Provider> = {
  groq: {
    id: 'groq',
    name: 'Groq',
    tagline: 'Fastest and cheapest. Free tier available.',
    api: 'openai',
    baseUrl: 'https://api.groq.com/openai/v1',
    keyUrl: 'https://console.groq.com/keys',
    keyPrefixHint: 'gsk_',
    sttModels: [
      { id: 'whisper-large-v3-turbo', label: 'Whisper large v3 turbo', note: 'Recommended' },
      { id: 'whisper-large-v3', label: 'Whisper large v3', note: 'Most accurate' },
    ],
    cleanupModels: [
      { id: 'openai/gpt-oss-20b', label: 'GPT-OSS 20B', note: 'Fast' },
      { id: 'llama-3.3-70b-versatile', label: 'Llama 3.3 70B' },
    ],
    approxCostPerMin: 0.00067,
    hue: '#F26B3A',
  },
  openai: {
    id: 'openai',
    name: 'OpenAI',
    tagline: 'Reliable accuracy across accents.',
    api: 'openai',
    baseUrl: 'https://api.openai.com/v1',
    keyUrl: 'https://platform.openai.com/api-keys',
    keyPrefixHint: 'sk-',
    sttModels: [
      { id: 'gpt-4o-mini-transcribe', label: 'GPT-4o mini transcribe', note: 'Recommended' },
      { id: 'gpt-4o-transcribe', label: 'GPT-4o transcribe' },
    ],
    cleanupModels: [
      { id: 'gpt-4.1-mini', label: 'GPT-4.1 mini' },
      { id: 'gpt-4.1-nano', label: 'GPT-4.1 nano', note: 'Cheapest' },
    ],
    approxCostPerMin: 0.003,
    hue: '#10A37F',
  },
  gemini: {
    id: 'gemini',
    name: 'Google Gemini',
    tagline: 'Transcribes and polishes in one call.',
    api: 'gemini',
    baseUrl: 'https://generativelanguage.googleapis.com/v1beta',
    keyUrl: 'https://aistudio.google.com/apikey',
    keyPrefixHint: 'AIza',
    // Flash-Lite first: in Dec 2026 it transcribed a dictation in about a second
    // while Flash took 15 to 95 s (Google short of capacity). Picking Gemini
    // for speech picks the first model.
    sttModels: [
      { id: 'gemini-flash-lite-latest', label: 'Gemini Flash-Lite', note: 'Recommended' },
      { id: 'gemini-flash-latest', label: 'Gemini Flash', note: 'Can be slow' },
    ],
    cleanupModels: [
      { id: 'gemini-flash-lite-latest', label: 'Gemini Flash-Lite' },
      { id: 'gemini-flash-latest', label: 'Gemini Flash' },
    ],
    approxCostPerMin: 0.005,
    hue: '#4C8DF6',
  },
  deepgram: {
    id: 'deepgram',
    name: 'Deepgram',
    tagline: 'Built for live, streaming speech.',
    api: 'deepgram',
    baseUrl: 'https://api.deepgram.com/v1',
    keyUrl: 'https://console.deepgram.com/',
    sttModels: [{ id: 'nova-3', label: 'Nova-3', note: 'Recommended' }],
    cleanupModels: [],
    approxCostPerMin: 0.0043,
    hue: '#13EF93',
  },
  openrouter: {
    id: 'openrouter',
    name: 'OpenRouter',
    tagline: 'One key for hundreds of text models.',
    api: 'openai',
    baseUrl: 'https://openrouter.ai/api/v1',
    keyUrl: 'https://openrouter.ai/keys',
    keyPrefixHint: 'sk-or-',
    sttModels: [],
    cleanupModels: [
      { id: 'google/gemini-flash-latest', label: 'Gemini Flash' },
      { id: 'openai/gpt-4.1-mini', label: 'GPT-4.1 mini' },
    ],
    hue: '#8B5CF6',
  },
  custom: {
    id: 'custom',
    name: 'Custom endpoint',
    tagline: 'Any OpenAI-compatible server, including local Whisper.',
    api: 'openai',
    baseUrl: 'http://localhost:8000/v1',
    keyUrl: '',
    sttModels: [{ id: 'whisper-1', label: 'whisper-1' }],
    cleanupModels: [{ id: 'default', label: 'default' }],
    hue: '#64748B',
  },
  local: {
    id: 'local',
    name: 'Offline',
    tagline: 'Runs on this computer. Private, free, no internet needed.',
    api: 'local',
    baseUrl: '',
    keyUrl: '',
    sttModels: [
      { id: 'parakeet-en', label: 'Parakeet (English)', note: 'Recommended · fastest and most accurate · 730 MB' },
      { id: 'parakeet-v3', label: 'Parakeet (25 European languages)', note: 'Fast, detects the language · 740 MB' },
      { id: 'small.en', label: 'Whisper small (English)', note: 'Smaller download · 190 MB' },
      { id: 'base.en', label: 'Whisper base (English)', note: 'Smallest · 150 MB' },
      { id: 'large-v3-turbo', label: 'Whisper large turbo (any language)', note: 'Most languages, slower · 575 MB' },
    ],
    // Windows for now (llama.cpp, downloaded on first use); Macs have Apple Intelligence.
    cleanupModels: [
      { id: 'qwen3.5-2b', label: 'Qwen 3.5 2B', note: 'Recommended · fast on any PC · 1.3 GB' },
      { id: 'gemma-4-e4b', label: 'Gemma 4 E4B', note: 'Best quality · best with a graphics card · 4.6 GB' },
    ],
    hue: '#0EA5E9',
  },
  apple: {
    id: 'apple',
    name: 'Apple Intelligence',
    tagline: 'Built into your Mac. Private, free, no key or download.',
    sttName: 'Apple speech',
    sttTagline: 'Built into your Mac. Private and fast, no key or download.',
    api: 'apple',
    baseUrl: '',
    keyUrl: '',
    sttModels: [{ id: 'on-device', label: 'On-device' }],
    cleanupModels: [{ id: 'on-device', label: 'On-device model' }],
    hue: '#A855F7',
  },
};

/** Providers that need no API key. */
export const KEYLESS: ProviderId[] = ['custom', 'local', 'apple'];

export const STT_PROVIDERS = (Object.values(PROVIDERS) as Provider[]).filter((p) => p.sttModels.length > 0);
export const CLEANUP_PROVIDERS = (Object.values(PROVIDERS) as Provider[]).filter(
  (p) => p.cleanupModels.length > 0,
);
