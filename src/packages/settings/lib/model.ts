export type ProviderId =
  "openrouter" | "gemini" | "openai" | "claude" | "groq" | "custom";

export type ApiKeyProviderId = ProviderId | "elevenlabs";

export type SttProviderId = "groq" | "openai";

export type TtsProviderId = "piper" | "openai_tts" | "elevenlabs";

export interface ProviderMetadata {
  readonly id: ProviderId;
  readonly label: string;
  readonly defaultModel: string;
  readonly requiresBaseUrl: boolean;
  readonly keyPlaceholder: string;
}

export interface ApiKeyProviderMetadata {
  readonly id: ApiKeyProviderId;
  readonly label: string;
  readonly keyPlaceholder: string;
}

export interface SttProviderMetadata {
  readonly id: SttProviderId;
  readonly label: string;
  readonly defaultModel: string;
  readonly requiredKeyProvider: ApiKeyProviderId;
}

export interface TtsProviderMetadata {
  readonly id: TtsProviderId;
  readonly label: string;
  readonly defaultVoice: string;
  readonly defaultModel: string | null;
  readonly requiredKeyProvider: ApiKeyProviderId | null;
  readonly description: string;
}

export interface LlmSlotConfig {
  readonly provider: ProviderId;
  readonly model: string;
  readonly base_url: string | null;
}

export interface SttConfig {
  readonly provider: SttProviderId;
  readonly model: string;
}

export interface TtsConfig {
  readonly provider: TtsProviderId;
  readonly voice: string;
  readonly model: string | null;
}

export interface ByokSettingsSnapshot {
  readonly fast_router: LlmSlotConfig;
  readonly vision_computer_use: LlmSlotConfig;
  readonly stt: SttConfig;
  readonly tts: TtsConfig;
  readonly configured_providers: readonly ApiKeyProviderId[];
}

export interface SlotValidationResult {
  readonly valid: boolean;
  readonly error: string | null;
  readonly normalized: LlmSlotConfig | null;
}

const PROVIDERS: readonly ProviderMetadata[] = [
  {
    id: "openrouter",
    label: "OpenRouter",
    defaultModel: "google/gemini-2.5-flash",
    requiresBaseUrl: false,
    keyPlaceholder: "sk-or-v1-...",
  },
  {
    id: "gemini",
    label: "Google Gemini",
    defaultModel: "gemini-2.5-flash",
    requiresBaseUrl: false,
    keyPlaceholder: "AIza...",
  },
  {
    id: "openai",
    label: "OpenAI",
    defaultModel: "gpt-4o-mini",
    requiresBaseUrl: false,
    keyPlaceholder: "sk-...",
  },
  {
    id: "claude",
    label: "Anthropic Claude",
    defaultModel: "claude-sonnet-4-20250514",
    requiresBaseUrl: false,
    keyPlaceholder: "sk-ant-...",
  },
  {
    id: "groq",
    label: "Groq",
    defaultModel: "llama-3.3-70b-versatile",
    requiresBaseUrl: false,
    keyPlaceholder: "gsk_...",
  },
  {
    id: "custom",
    label: "Custom (OpenAI-Compatible)",
    defaultModel: "qwen2.5-72b",
    requiresBaseUrl: true,
    keyPlaceholder: "sk-...",
  },
];

const API_KEY_PROVIDERS: readonly ApiKeyProviderMetadata[] = [
  ...PROVIDERS.map(({ id, label, keyPlaceholder }) => ({
    id,
    label,
    keyPlaceholder,
  })),
  {
    id: "elevenlabs",
    label: "ElevenLabs (Optional Cloud TTS)",
    keyPlaceholder: "sk_...",
  },
];

const STT_PROVIDERS: readonly SttProviderMetadata[] = [
  {
    id: "groq",
    label: "Groq — Whisper Large v3 Turbo",
    defaultModel: "whisper-large-v3-turbo",
    requiredKeyProvider: "groq",
  },
  {
    id: "openai",
    label: "OpenAI — Whisper Large v3 Turbo",
    defaultModel: "whisper-large-v3-turbo",
    requiredKeyProvider: "openai",
  },
];

const TTS_PROVIDERS: readonly TtsProviderMetadata[] = [
  {
    id: "piper",
    label: "Piper TTS (Offline Default)",
    defaultVoice: "auto",
    defaultModel: null,
    requiredKeyProvider: null,
    description:
      "Bundled offline English & Arabic MSA voices (with automatic Arabic tashkeel). Zero cost.",
  },
  {
    id: "openai_tts",
    label: "OpenAI TTS (Optional Cloud)",
    defaultVoice: "alloy",
    defaultModel: "tts-1",
    requiredKeyProvider: "openai",
    description:
      "Higher-fidelity cloud speech via your OpenAI key; falls back locally to Piper TTS if offline or rate-limited.",
  },
  {
    id: "elevenlabs",
    label: "ElevenLabs (Optional Cloud)",
    defaultVoice: "21m00Tcm4TlvDq8ikWAM",
    defaultModel: "eleven_multilingual_v2",
    requiredKeyProvider: "elevenlabs",
    description:
      "High-fidelity multilingual voices via your ElevenLabs key; falls back locally to Piper TTS on failure.",
  },
];

const PROVIDER_SET = new Set<string>(PROVIDERS.map((p) => p.id));
const API_KEY_PROVIDER_SET = new Set<string>(
  API_KEY_PROVIDERS.map((p) => p.id)
);
const STT_PROVIDER_SET = new Set<string>(STT_PROVIDERS.map((p) => p.id));
const TTS_PROVIDER_SET = new Set<string>(TTS_PROVIDERS.map((p) => p.id));

function isProviderId(value: unknown): value is ProviderId {
  return typeof value === "string" && PROVIDER_SET.has(value);
}

function isApiKeyProviderId(value: unknown): value is ApiKeyProviderId {
  return typeof value === "string" && API_KEY_PROVIDER_SET.has(value);
}

function isSttProviderId(value: unknown): value is SttProviderId {
  return typeof value === "string" && STT_PROVIDER_SET.has(value);
}

function isTtsProviderId(value: unknown): value is TtsProviderId {
  return typeof value === "string" && TTS_PROVIDER_SET.has(value);
}

export function listProviders(): readonly ProviderMetadata[] {
  return PROVIDERS;
}

export function listApiKeyProviders(): readonly ApiKeyProviderMetadata[] {
  return API_KEY_PROVIDERS;
}

export function listSttProviders(): readonly SttProviderMetadata[] {
  return STT_PROVIDERS;
}

export function listTtsProviders(): readonly TtsProviderMetadata[] {
  return TTS_PROVIDERS;
}

export function buildDefaultSnapshot(): ByokSettingsSnapshot {
  return {
    fast_router: {
      provider: "openrouter",
      model: "google/gemini-2.5-flash",
      base_url: null,
    },
    vision_computer_use: {
      provider: "openrouter",
      model: "anthropic/claude-sonnet-4",
      base_url: null,
    },
    stt: {
      provider: "groq",
      model: "whisper-large-v3-turbo",
    },
    tts: {
      provider: "piper",
      voice: "auto",
      model: null,
    },
    configured_providers: [],
  };
}

export function validateSlot(slot: LlmSlotConfig): SlotValidationResult {
  if (!isProviderId(slot.provider)) {
    return {
      valid: false,
      error: "Unsupported LLM provider.",
      normalized: null,
    };
  }

  const model = slot.model.trim();
  if (!model) {
    return {
      valid: false,
      error: "Model ID cannot be empty.",
      normalized: null,
    };
  }

  const rawUrl =
    slot.provider === "custom" && slot.base_url !== null
      ? slot.base_url.trim()
      : "";
  const baseUrl = rawUrl.length > 0 ? rawUrl : null;

  if (baseUrl !== null) {
    if (/[\s\u0000-\u001F\u007F]/.test(baseUrl)) {
      return {
        valid: false,
        error: "Base URL cannot contain whitespace or control characters.",
        normalized: null,
      };
    }

    const match = /^https?:\/\/([^/?#]+)/i.exec(baseUrl);
    if (!match || !match[1]) {
      return {
        valid: false,
        error: "Base URL must be a valid http:// or https:// URL.",
        normalized: null,
      };
    }
  }

  if (slot.provider === "custom" && baseUrl === null) {
    return {
      valid: false,
      error: "Custom provider requires an http:// or https:// base URL.",
      normalized: null,
    };
  }

  return {
    valid: true,
    error: null,
    normalized: {
      provider: slot.provider,
      model,
      base_url: baseUrl,
    },
  };
}

export function validateSlots(
  fastRouter: LlmSlotConfig,
  visionComputerUse: LlmSlotConfig
): {
  valid: boolean;
  error: string | null;
  fastRouter?: LlmSlotConfig;
  visionComputerUse?: LlmSlotConfig;
} {
  const fastCheck = validateSlot(fastRouter);
  if (!fastCheck.valid || !fastCheck.normalized) {
    return { valid: false, error: `Fast/Router: ${fastCheck.error}` };
  }
  const visionCheck = validateSlot(visionComputerUse);
  if (!visionCheck.valid || !visionCheck.normalized) {
    return {
      valid: false,
      error: `Vision/Computer Use: ${visionCheck.error}`,
    };
  }
  return {
    valid: true,
    error: null,
    fastRouter: fastCheck.normalized,
    visionComputerUse: visionCheck.normalized,
  };
}

export function validateSpeech(
  stt: SttConfig,
  tts: TtsConfig
): {
  valid: boolean;
  error: string | null;
  stt?: SttConfig;
  tts?: TtsConfig;
} {
  if (!isSttProviderId(stt.provider)) {
    return { valid: false, error: "Unsupported Cloud STT provider." };
  }
  const sttModel = stt.model.trim();
  if (!sttModel) {
    return { valid: false, error: "STT model ID cannot be empty." };
  }

  if (!isTtsProviderId(tts.provider)) {
    return { valid: false, error: "Unsupported TTS provider." };
  }
  const rawVoice = tts.voice.trim();
  const normalizedVoice =
    tts.provider === "piper" ? rawVoice || "auto" : rawVoice;
  if (!normalizedVoice) {
    return { valid: false, error: "Cloud TTS voice ID cannot be empty." };
  }
  const normalizedModel =
    tts.provider === "piper"
      ? null
      : tts.model && tts.model.trim().length > 0
        ? tts.model.trim()
        : null;

  return {
    valid: true,
    error: null,
    stt: {
      provider: stt.provider,
      model: sttModel,
    },
    tts: {
      provider: tts.provider,
      voice: normalizedVoice,
      model: normalizedModel,
    },
  };
}

export function hasConfiguredKey(
  snapshot: ByokSettingsSnapshot,
  provider: ApiKeyProviderId
): boolean {
  return snapshot.configured_providers.includes(provider);
}

function sanitizeSlot(raw: unknown, fallback: LlmSlotConfig): LlmSlotConfig {
  if (typeof raw !== "object" || raw === null) {
    return fallback;
  }
  const candidate = raw as Record<string, unknown>;
  const provider = isProviderId(candidate.provider)
    ? candidate.provider
    : fallback.provider;
  const model =
    typeof candidate.model === "string" && candidate.model.trim()
      ? candidate.model.trim()
      : fallback.model;
  const baseUrl =
    typeof candidate.base_url === "string" && candidate.base_url.trim()
      ? candidate.base_url.trim()
      : null;

  return {
    provider,
    model,
    base_url: baseUrl,
  };
}

function sanitizeStt(raw: unknown, fallback: SttConfig): SttConfig {
  if (typeof raw !== "object" || raw === null) {
    return fallback;
  }
  const candidate = raw as Record<string, unknown>;
  const provider = isSttProviderId(candidate.provider)
    ? candidate.provider
    : fallback.provider;
  const model =
    typeof candidate.model === "string" && candidate.model.trim()
      ? candidate.model.trim()
      : fallback.model;
  return { provider, model };
}

function sanitizeTts(raw: unknown, fallback: TtsConfig): TtsConfig {
  if (typeof raw !== "object" || raw === null) {
    return fallback;
  }
  const candidate = raw as Record<string, unknown>;
  const provider = isTtsProviderId(candidate.provider)
    ? candidate.provider
    : fallback.provider;
  const voice =
    typeof candidate.voice === "string" && candidate.voice.trim()
      ? candidate.voice.trim()
      : fallback.voice;
  const model =
    provider === "piper"
      ? null
      : typeof candidate.model === "string" && candidate.model.trim()
        ? candidate.model.trim()
        : null;
  return { provider, voice, model };
}

export function sanitizeSnapshot(raw: unknown): ByokSettingsSnapshot {
  const defaults = buildDefaultSnapshot();
  if (typeof raw !== "object" || raw === null) {
    return defaults;
  }
  const obj = raw as Record<string, unknown>;
  const configured = Array.isArray(obj.configured_providers)
    ? obj.configured_providers.filter(isApiKeyProviderId)
    : [];

  return {
    fast_router: sanitizeSlot(obj.fast_router, defaults.fast_router),
    vision_computer_use: sanitizeSlot(
      obj.vision_computer_use,
      defaults.vision_computer_use
    ),
    stt: sanitizeStt(obj.stt, defaults.stt),
    tts: sanitizeTts(obj.tts, defaults.tts),
    configured_providers: Array.from(new Set(configured)),
  };
}
