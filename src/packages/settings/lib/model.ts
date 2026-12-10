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

export interface SafetySettingsSnapshot {
  readonly category_locks: CategoryLocksSnapshot;
  readonly touch_id_enabled: boolean;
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
  return {
    category_locks: {
      file_deletion: Boolean(locksObj.file_deletion),
      messaging_and_email: Boolean(locksObj.messaging_and_email),
      system_and_security: Boolean(locksObj.system_and_security),
      computer_use_sensitive: Boolean(locksObj.computer_use_sensitive),
    },
    touch_id_enabled: Boolean(obj.touch_id_enabled),
  };
}

export const DEFAULT_SESSION_TIMEOUT_SECONDS = 300;
export const MAX_SESSION_TIMEOUT_SECONDS = 86_400;

export interface MemorySettingsSnapshot {
  readonly session_timeout_seconds: number;
}

export function buildDefaultMemorySettingsSnapshot(): MemorySettingsSnapshot {
  return {
    session_timeout_seconds: DEFAULT_SESSION_TIMEOUT_SECONDS,
  };
}

export function validateMemorySettings(memory: MemorySettingsSnapshot): {
  valid: boolean;
  error: string | null;
  normalized: MemorySettingsSnapshot | null;
} {
  const raw = memory?.session_timeout_seconds;
  if (
    typeof raw !== "number" ||
    !Number.isFinite(raw) ||
    !Number.isInteger(raw)
  ) {
    return {
      valid: false,
      error: "Session timeout must be a whole number of seconds.",
      normalized: null,
    };
  }
  if (raw < 0 || raw > MAX_SESSION_TIMEOUT_SECONDS) {
    return {
      valid: false,
      error: `Session timeout must be between 0 and ${MAX_SESSION_TIMEOUT_SECONDS} seconds.`,
      normalized: null,
    };
  }
  return {
    valid: true,
    error: null,
    normalized: { session_timeout_seconds: raw },
  };
}

export function sanitizeMemorySettingsSnapshot(
  raw: unknown
): MemorySettingsSnapshot {
  if (typeof raw !== "object" || raw === null) {
    return buildDefaultMemorySettingsSnapshot();
  }
  const obj = raw as Record<string, unknown>;
  const check = validateMemorySettings({
    session_timeout_seconds:
      typeof obj.session_timeout_seconds === "number"
        ? Math.floor(obj.session_timeout_seconds)
        : DEFAULT_SESSION_TIMEOUT_SECONDS,
  });
  return check.normalized ?? buildDefaultMemorySettingsSnapshot();
}

export type AuditPurgeScope = "all" | "date_range";

export interface AuditLogEntry {
  readonly id: number;
  readonly created_at: string;
  readonly created_at_ms: number;
  readonly cmd_id: string;
  readonly command_text: string;
  readonly voiceprint_status: string;
  readonly voiceprint_score: number | null;
  readonly handled_by: string;
  readonly action: string;
  readonly tool_tier: number | null;
  readonly tool_name: string | null;
  readonly action_summary: string | null;
  readonly outcome: string;
  readonly reply_text: string;
  readonly error_code: string | null;
}

export interface AuditLogQuery {
  readonly search?: string;
  readonly outcome?: string;
  readonly voiceprint_status?: string;
  readonly tool_name?: string;
  readonly start_at?: string;
  readonly end_at?: string;
  readonly limit?: number;
  readonly offset?: number;
}

export interface AuditLogPage {
  readonly entries: readonly AuditLogEntry[];
  readonly total_count: number;
}

export interface AuditPurgeRequest {
  readonly scope: AuditPurgeScope;
  readonly start_at?: string;
  readonly end_at?: string;
}

export interface AuditPurgeResult {
  readonly scope: AuditPurgeScope;
  readonly deleted: number;
}

export function buildDefaultAuditLogPage(): AuditLogPage {
  return {
    entries: [],
    total_count: 0,
  };
}

export function normalizeAuditQuery(query: AuditLogQuery = {}): AuditLogQuery {
  const clean = (val: string | undefined): string | undefined => {
    const trimmed = val?.trim();
    return trimmed ? trimmed : undefined;
  };
  return {
    search: clean(query.search),
    outcome: clean(query.outcome),
    voiceprint_status: clean(query.voiceprint_status),
    tool_name: clean(query.tool_name),
    start_at: clean(query.start_at),
    end_at: clean(query.end_at),
    limit:
      typeof query.limit === "number" && Number.isFinite(query.limit)
        ? Math.max(1, Math.min(500, Math.floor(query.limit)))
        : 100,
    offset:
      typeof query.offset === "number" && Number.isFinite(query.offset)
        ? Math.max(0, Math.floor(query.offset))
        : 0,
  };
}

export function validateAuditPurgeRequest(request: AuditPurgeRequest): {
  valid: boolean;
  error: string | null;
  normalized: AuditPurgeRequest | null;
} {
  if (request.scope === "all") {
    return { valid: true, error: null, normalized: { scope: "all" } };
  }
  if (request.scope === "date_range") {
    const startAt = request.start_at?.trim() || undefined;
    const endAt = request.end_at?.trim() || undefined;
    if (!startAt && !endAt) {
      return {
        valid: false,
        error:
          "Date-range purge requires at least a start date or an end date.",
        normalized: null,
      };
    }
    return {
      valid: true,
      error: null,
      normalized: {
        scope: "date_range",
        start_at: startAt,
        end_at: endAt,
      },
    };
  }
  return {
    valid: false,
    error: "Unsupported purge scope.",
    normalized: null,
  };
}

function sanitizeAuditEntry(raw: unknown): AuditLogEntry | null {
  if (typeof raw !== "object" || raw === null) {
    return null;
  }
  const obj = raw as Record<string, unknown>;
  return {
    id: typeof obj.id === "number" ? obj.id : 0,
    created_at: typeof obj.created_at === "string" ? obj.created_at : "",
    created_at_ms:
      typeof obj.created_at_ms === "number" ? obj.created_at_ms : 0,
    cmd_id: typeof obj.cmd_id === "string" ? obj.cmd_id : "",
    command_text: typeof obj.command_text === "string" ? obj.command_text : "",
    voiceprint_status:
      typeof obj.voiceprint_status === "string"
        ? obj.voiceprint_status
        : "unknown",
    voiceprint_score:
      typeof obj.voiceprint_score === "number" ? obj.voiceprint_score : null,
    handled_by: typeof obj.handled_by === "string" ? obj.handled_by : "",
    action: typeof obj.action === "string" ? obj.action : "",
    tool_tier: typeof obj.tool_tier === "number" ? obj.tool_tier : null,
    tool_name: typeof obj.tool_name === "string" ? obj.tool_name : null,
    action_summary:
      typeof obj.action_summary === "string" ? obj.action_summary : null,
    outcome: typeof obj.outcome === "string" ? obj.outcome : "",
    reply_text: typeof obj.reply_text === "string" ? obj.reply_text : "",
    error_code: typeof obj.error_code === "string" ? obj.error_code : null,
  };
}

export function sanitizeAuditLogPage(raw: unknown): AuditLogPage {
  if (typeof raw !== "object" || raw === null) {
    return buildDefaultAuditLogPage();
  }
  const obj = raw as Record<string, unknown>;
  const rawEntries = Array.isArray(obj.entries) ? obj.entries : [];
  const entries = rawEntries
    .map(sanitizeAuditEntry)
    .filter((entry): entry is AuditLogEntry => entry !== null);
  const totalCount =
    typeof obj.total_count === "number" && Number.isFinite(obj.total_count)
      ? Math.max(0, Math.floor(obj.total_count))
      : entries.length;
  return {
    entries,
    total_count: totalCount,
  };
}

export function sanitizeAuditPurgeResult(raw: unknown): AuditPurgeResult {
  if (typeof raw !== "object" || raw === null) {
    return { scope: "all", deleted: 0 };
  }
  const obj = raw as Record<string, unknown>;
  return {
    scope: obj.scope === "date_range" ? "date_range" : "all",
    deleted:
      typeof obj.deleted === "number" && Number.isFinite(obj.deleted)
        ? Math.max(0, Math.floor(obj.deleted))
        : 0,
  };
}
