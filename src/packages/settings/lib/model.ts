export type ProviderId =
  "openrouter" | "gemini" | "openai" | "claude" | "groq" | "custom";

export type ApiKeyProviderId = ProviderId | "elevenlabs";

export type SttProviderId = "groq" | "openai";

export type TtsProviderId = "piper" | "openai_tts" | "elevenlabs";

export type VoiceprintStatusId = "unenrolled" | "enrolled" | "skipped_ptt_only";

export interface VoiceprintSnapshot {
  readonly status: VoiceprintStatusId;
  readonly enrolled_at_epoch_ms: number | null;
  readonly phrases_required: number;
  readonly phrases_recorded: number;
  readonly standard_threshold: number;
  readonly strict_threshold: number;
  readonly model_available: boolean;
  readonly wake_word_models_available: boolean;
}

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

    let parsed: URL;
    try {
      parsed = new URL(baseUrl);
    } catch {
      return {
        valid: false,
        error: "Base URL must be a valid http:// or https:// URL.",
        normalized: null,
      };
    }
    if (
      (parsed.protocol !== "http:" && parsed.protocol !== "https:") ||
      !parsed.hostname
    ) {
      return {
        valid: false,
        error: "Base URL must be a valid http:// or https:// URL.",
        normalized: null,
      };
    }
    if (parsed.username || parsed.password) {
      return {
        valid: false,
        error: "Base URL must not embed credentials (user:pass@host).",
        normalized: null,
      };
    }
    const cleanHost = parsed.hostname
      .replace(/^\[|\]$/g, "")
      .replace(/\.$/, "")
      .toLowerCase();
    const isBlockedIpv6LinkLocal = /^fe[89ab][0-9a-f]:/.test(cleanHost);
    const isBlockedMetadataIpv6 = /^fd00:0*ec2:(?::|0+:)*0*254$/.test(
      cleanHost
    );
    const mappedIpv4Match = cleanHost.match(/^::ffff:([0-9a-f]+):([0-9a-f]+)$/);
    const isBlockedMappedIpv4 = mappedIpv4Match
      ? (() => {
          const hi = Number.parseInt(mappedIpv4Match[1], 16);
          const lo = Number.parseInt(mappedIpv4Match[2], 16);
          const o1 = (hi >> 8) & 0xff;
          const o2 = hi & 0xff;
          return (
            (o1 === 169 && o2 === 254) || (o1 === 0 && o2 === 0 && lo === 0)
          );
        })()
      : cleanHost.startsWith("::ffff:169.254.") ||
        cleanHost === "::ffff:0.0.0.0";
    const isBlockedHost =
      cleanHost === "169.254.169.254" ||
      cleanHost.startsWith("169.254.") ||
      cleanHost === "fd00:ec2::254" ||
      isBlockedMetadataIpv6 ||
      isBlockedIpv6LinkLocal ||
      isBlockedMappedIpv4 ||
      cleanHost === "0.0.0.0" ||
      cleanHost === "::" ||
      cleanHost === "metadata.google.internal" ||
      cleanHost === "metadata.goog";
    if (isBlockedHost) {
      return {
        valid: false,
        error: "Base URL targets a disallowed metadata or link-local address.",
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

function sanitizeTrimmedString(raw: unknown, fallback: string): string {
  return typeof raw === "string" && raw.trim() ? raw.trim() : fallback;
}

function sanitizeSlot(raw: unknown, fallback: LlmSlotConfig): LlmSlotConfig {
  if (typeof raw !== "object" || raw === null) {
    return fallback;
  }
  const candidate = raw as Record<string, unknown>;
  const provider = isProviderId(candidate.provider)
    ? candidate.provider
    : fallback.provider;
  const model = sanitizeTrimmedString(candidate.model, fallback.model);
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
  return {
    provider,
    model: sanitizeTrimmedString(candidate.model, fallback.model),
  };
}

function sanitizeTts(raw: unknown, fallback: TtsConfig): TtsConfig {
  if (typeof raw !== "object" || raw === null) {
    return fallback;
  }
  const candidate = raw as Record<string, unknown>;
  const provider = isTtsProviderId(candidate.provider)
    ? candidate.provider
    : fallback.provider;
  const voice = sanitizeTrimmedString(candidate.voice, fallback.voice);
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

const VOICEPRINT_STATUS_SET = new Set<string>([
  "unenrolled",
  "enrolled",
  "skipped_ptt_only",
]);

function isVoiceprintStatusId(value: unknown): value is VoiceprintStatusId {
  return typeof value === "string" && VOICEPRINT_STATUS_SET.has(value);
}

export function buildDefaultVoiceprintSnapshot(): VoiceprintSnapshot {
  return {
    status: "unenrolled",
    enrolled_at_epoch_ms: null,
    phrases_required: 3,
    phrases_recorded: 0,
    standard_threshold: 0.6,
    strict_threshold: 0.75,
    model_available: false,
    wake_word_models_available: false,
  };
}

export function sanitizeVoiceprintSnapshot(raw: unknown): VoiceprintSnapshot {
  const defaults = buildDefaultVoiceprintSnapshot();
  if (typeof raw !== "object" || raw === null) {
    return defaults;
  }
  const obj = raw as Record<string, unknown>;
  const status = isVoiceprintStatusId(obj.status)
    ? obj.status
    : defaults.status;
  const phrasesRequired =
    typeof obj.phrases_required === "number" &&
    Number.isFinite(obj.phrases_required) &&
    obj.phrases_required > 0
      ? Math.floor(obj.phrases_required)
      : defaults.phrases_required;
  const phrasesRecorded =
    typeof obj.phrases_recorded === "number" &&
    Number.isFinite(obj.phrases_recorded) &&
    obj.phrases_recorded >= 0
      ? Math.min(phrasesRequired, Math.floor(obj.phrases_recorded))
      : defaults.phrases_recorded;
  const enrolledAt =
    status === "enrolled" &&
    typeof obj.enrolled_at_epoch_ms === "number" &&
    Number.isFinite(obj.enrolled_at_epoch_ms)
      ? obj.enrolled_at_epoch_ms
      : null;
  const standardThreshold =
    typeof obj.standard_threshold === "number" &&
    Number.isFinite(obj.standard_threshold)
      ? obj.standard_threshold
      : defaults.standard_threshold;
  const strictThreshold =
    typeof obj.strict_threshold === "number" &&
    Number.isFinite(obj.strict_threshold)
      ? obj.strict_threshold
      : defaults.strict_threshold;

  return {
    status,
    enrolled_at_epoch_ms: enrolledAt,
    phrases_required: phrasesRequired,
    phrases_recorded: phrasesRecorded,
    standard_threshold: standardThreshold,
    strict_threshold: strictThreshold,
    model_available: Boolean(obj.model_available),
    wake_word_models_available: Boolean(obj.wake_word_models_available),
  };
}

export type CategoryLockId =
  | "file_deletion"
  | "messaging_and_email"
  | "system_and_security"
  | "computer_use_sensitive";

export interface CategoryLockMetadata {
  readonly id: CategoryLockId;
  readonly label: string;
  readonly description: string;
}

export interface CategoryLocksSnapshot {
  readonly file_deletion: boolean;
  readonly messaging_and_email: boolean;
  readonly system_and_security: boolean;
  readonly computer_use_sensitive: boolean;
}

export const MIN_VOICEPRINT_THRESHOLD = 0.4;
export const MAX_VOICEPRINT_THRESHOLD = 0.95;
export const DEFAULT_STANDARD_THRESHOLD = 0.6;
export const DEFAULT_STRICT_THRESHOLD = 0.75;
export const DEFAULT_KILL_SWITCH_HOTKEY = "Cmd+Shift+Escape";
export const MIN_COMPUTER_USE_STEP_LIMIT = 5;
export const MAX_COMPUTER_USE_STEP_LIMIT = 100;
export const DEFAULT_COMPUTER_USE_STEP_LIMIT = 25;

export interface SafetySettingsSnapshot {
  readonly category_locks: CategoryLocksSnapshot;
  readonly touch_id_enabled: boolean;
  readonly custom_sensitive_keywords: readonly string[];
  readonly standard_threshold: number;
  readonly strict_threshold: number;
  readonly kill_switch_hotkey: string;
  readonly computer_use_step_limit: number;
}

export interface SafetyValidationResult {
  readonly valid: boolean;
  readonly error: string | null;
  readonly normalized: SafetySettingsSnapshot | null;
}

const VALID_HOTKEY_KEYS: Readonly<Record<string, string>> = {
  escape: "Escape",
  esc: "Escape",
  space: "Space",
  spacebar: "Space",
  tab: "Tab",
  enter: "Enter",
  return: "Enter",
  backspace: "Backspace",
  delete: "Backspace",
  ...Object.fromEntries(
    Array.from({ length: 12 }, (_, idx) => [`f${idx + 1}`, `F${idx + 1}`])
  ),
  ...Object.fromEntries(
    "abcdefghijklmnopqrstuvwxyz".split("").flatMap((ch) => [
      [ch, ch.toUpperCase()],
      [`key${ch}`, ch.toUpperCase()],
    ])
  ),
  ...Object.fromEntries(
    "0123456789".split("").flatMap((d) => [
      [d, d],
      [`digit${d}`, d],
    ])
  ),
};

export function normalizeKillSwitchHotkey(raw: string): string | null {
  const parts = raw
    .trim()
    .split("+")
    .map((p) => p.trim())
    .filter(Boolean);
  if (parts.length < 2) {
    return null;
  }

  let hasCmd = false;
  let hasCtrl = false;
  let hasAlt = false;
  let hasShift = false;

  for (let i = 0; i < parts.length - 1; i += 1) {
    const mod = parts[i].toLowerCase();
    if (
      mod === "cmd" ||
      mod === "command" ||
      mod === "meta" ||
      mod === "super"
    ) {
      if (hasCmd) return null;
      hasCmd = true;
    } else if (mod === "ctrl" || mod === "control") {
      if (hasCtrl) return null;
      hasCtrl = true;
    } else if (mod === "alt" || mod === "opt" || mod === "option") {
      if (hasAlt) return null;
      hasAlt = true;
    } else if (mod === "shift") {
      if (hasShift) return null;
      hasShift = true;
    } else {
      return null;
    }
  }

  const keyRaw = parts[parts.length - 1].toLowerCase();
  const canonicalKey = VALID_HOTKEY_KEYS[keyRaw];
  if (!canonicalKey) {
    return null;
  }

  const normalizedParts: string[] = [];
  if (hasCmd) normalizedParts.push("Cmd");
  if (hasCtrl) normalizedParts.push("Ctrl");
  if (hasAlt) normalizedParts.push("Alt");
  if (hasShift) normalizedParts.push("Shift");
  normalizedParts.push(canonicalKey);
  return normalizedParts.join("+");
}

function normalizeCustomSensitiveKeywords(
  keywords: readonly unknown[]
): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const item of keywords) {
    if (typeof item !== "string") continue;
    const cleaned = item.trim().toLowerCase();
    if (cleaned.length > 0 && !seen.has(cleaned)) {
      seen.add(cleaned);
      out.push(cleaned);
    }
  }
  return out;
}

export function validateSafetySettings(
  safety: SafetySettingsSnapshot
): SafetyValidationResult {
  const standard = Number(safety.standard_threshold);
  const strict = Number(safety.strict_threshold);
  if (
    !Number.isFinite(standard) ||
    !Number.isFinite(strict) ||
    standard < MIN_VOICEPRINT_THRESHOLD ||
    strict > MAX_VOICEPRINT_THRESHOLD ||
    standard > strict
  ) {
    return {
      valid: false,
      error: `Voiceprint thresholds must satisfy ${MIN_VOICEPRINT_THRESHOLD.toFixed(2)} <= standard <= strict <= ${MAX_VOICEPRINT_THRESHOLD.toFixed(2)}.`,
      normalized: null,
    };
  }

  const hotkey = normalizeKillSwitchHotkey(safety.kill_switch_hotkey ?? "");
  if (!hotkey) {
    return {
      valid: false,
      error:
        "Kill Switch hotkey must combine modifier(s) (Cmd, Ctrl, Alt, Shift) with a supported key (e.g. Cmd+Shift+Escape).",
      normalized: null,
    };
  }

  for (const kw of safety.custom_sensitive_keywords ?? []) {
    if (/[\u0000-\u001f\u007f]/.test(kw)) {
      return {
        valid: false,
        error: "Custom sensitive keywords cannot contain control characters.",
        normalized: null,
      };
    }
  }

  const rawStepLimit = Number(
    safety.computer_use_step_limit ?? DEFAULT_COMPUTER_USE_STEP_LIMIT
  );
  if (
    !Number.isInteger(rawStepLimit) ||
    rawStepLimit < MIN_COMPUTER_USE_STEP_LIMIT ||
    rawStepLimit > MAX_COMPUTER_USE_STEP_LIMIT
  ) {
    return {
      valid: false,
      error: `Computer Use Step Limit must be an integer between ${MIN_COMPUTER_USE_STEP_LIMIT} and ${MAX_COMPUTER_USE_STEP_LIMIT}.`,
      normalized: null,
    };
  }

  return {
    valid: true,
    error: null,
    normalized: {
      category_locks: {
        file_deletion: Boolean(safety.category_locks?.file_deletion),
        messaging_and_email: Boolean(
          safety.category_locks?.messaging_and_email
        ),
        system_and_security: Boolean(
          safety.category_locks?.system_and_security
        ),
        computer_use_sensitive: Boolean(
          safety.category_locks?.computer_use_sensitive
        ),
      },
      touch_id_enabled: Boolean(safety.touch_id_enabled),
      custom_sensitive_keywords: normalizeCustomSensitiveKeywords(
        safety.custom_sensitive_keywords ?? []
      ),
      standard_threshold: Math.round(standard * 100) / 100,
      strict_threshold: Math.round(strict * 100) / 100,
      kill_switch_hotkey: hotkey,
      computer_use_step_limit: rawStepLimit,
    },
  };
}

const CATEGORY_LOCKS: readonly CategoryLockMetadata[] = [
  {
    id: "file_deletion",
    label: "File Deletion",
    description:
      "Deterministically block trashing or deleting files and uninstalling apps.",
  },
  {
    id: "messaging_and_email",
    label: "Messaging & Email",
    description:
      "Deterministically block sending messages, emails, calls, or pressing Return in focused text fields.",
  },
  {
    id: "system_and_security",
    label: "System & Security",
    description:
      "Deterministically block quitting apps or changing security, power, or shell commands.",
  },
  {
    id: "computer_use_sensitive",
    label: "Computer Use Sensitive Actions",
    description:
      "Deterministically block Computer Use clicks on payments, authorizations, or sensitive confirmations.",
  },
];

export function listCategoryLocks(): readonly CategoryLockMetadata[] {
  return CATEGORY_LOCKS;
}

export function buildDefaultSafetySettingsSnapshot(): SafetySettingsSnapshot {
  return {
    category_locks: {
      file_deletion: false,
      messaging_and_email: false,
      system_and_security: false,
      computer_use_sensitive: false,
    },
    touch_id_enabled: false,
    custom_sensitive_keywords: [],
    standard_threshold: DEFAULT_STANDARD_THRESHOLD,
    strict_threshold: DEFAULT_STRICT_THRESHOLD,
    kill_switch_hotkey: DEFAULT_KILL_SWITCH_HOTKEY,
    computer_use_step_limit: DEFAULT_COMPUTER_USE_STEP_LIMIT,
  };
}

export function sanitizeSafetySettingsSnapshot(
  raw: unknown
): SafetySettingsSnapshot {
  const defaults = buildDefaultSafetySettingsSnapshot();
  if (typeof raw !== "object" || raw === null) {
    return defaults;
  }
  const obj = raw as Record<string, unknown>;
  const locksObj =
    typeof obj.category_locks === "object" && obj.category_locks !== null
      ? (obj.category_locks as Record<string, unknown>)
      : {};
  const rawStandard =
    typeof obj.standard_threshold === "number" &&
    Number.isFinite(obj.standard_threshold)
      ? obj.standard_threshold
      : defaults.standard_threshold;
  const rawStrict =
    typeof obj.strict_threshold === "number" &&
    Number.isFinite(obj.strict_threshold)
      ? obj.strict_threshold
      : defaults.strict_threshold;
  const validThresholds =
    rawStandard >= MIN_VOICEPRINT_THRESHOLD &&
    rawStrict <= MAX_VOICEPRINT_THRESHOLD &&
    rawStandard <= rawStrict;
  const rawHotkey =
    typeof obj.kill_switch_hotkey === "string"
      ? normalizeKillSwitchHotkey(obj.kill_switch_hotkey)
      : null;
  const rawStepLimit = Number(obj.computer_use_step_limit);
  const validStepLimit =
    Number.isInteger(rawStepLimit) &&
    rawStepLimit >= MIN_COMPUTER_USE_STEP_LIMIT &&
    rawStepLimit <= MAX_COMPUTER_USE_STEP_LIMIT;

  return {
    category_locks: {
      file_deletion: Boolean(locksObj.file_deletion),
      messaging_and_email: Boolean(locksObj.messaging_and_email),
      system_and_security: Boolean(locksObj.system_and_security),
      computer_use_sensitive: Boolean(locksObj.computer_use_sensitive),
    },
    touch_id_enabled: Boolean(obj.touch_id_enabled),
    custom_sensitive_keywords: Array.isArray(obj.custom_sensitive_keywords)
      ? normalizeCustomSensitiveKeywords(obj.custom_sensitive_keywords)
      : defaults.custom_sensitive_keywords,
    standard_threshold: validThresholds
      ? Math.round(rawStandard * 100) / 100
      : defaults.standard_threshold,
    strict_threshold: validThresholds
      ? Math.round(rawStrict * 100) / 100
      : defaults.strict_threshold,
    kill_switch_hotkey: rawHotkey ?? defaults.kill_switch_hotkey,
    computer_use_step_limit: validStepLimit
      ? rawStepLimit
      : defaults.computer_use_step_limit,
  };
}
