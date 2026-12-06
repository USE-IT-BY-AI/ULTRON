export type ProviderId =
  "openrouter" | "gemini" | "openai" | "claude" | "groq" | "custom";

export interface ProviderMetadata {
  readonly id: ProviderId;
  readonly label: string;
  readonly defaultModel: string;
  readonly requiresBaseUrl: boolean;
  readonly keyPlaceholder: string;
}

export interface LlmSlotConfig {
  readonly provider: ProviderId;
  readonly model: string;
  readonly base_url: string | null;
}

export interface ByokSettingsSnapshot {
  readonly fast_router: LlmSlotConfig;
  readonly vision_computer_use: LlmSlotConfig;
  readonly configured_providers: readonly ProviderId[];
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

const PROVIDER_SET = new Set<string>(PROVIDERS.map((p) => p.id));

function isProviderId(value: unknown): value is ProviderId {
  return typeof value === "string" && PROVIDER_SET.has(value);
}

export function listProviders(): readonly ProviderMetadata[] {
  return PROVIDERS;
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

export function hasConfiguredKey(
  snapshot: ByokSettingsSnapshot,
  provider: ProviderId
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

export function sanitizeSnapshot(raw: unknown): ByokSettingsSnapshot {
  const defaults = buildDefaultSnapshot();
  if (typeof raw !== "object" || raw === null) {
    return defaults;
  }
  const obj = raw as Record<string, unknown>;
  const configured = Array.isArray(obj.configured_providers)
    ? obj.configured_providers.filter(isProviderId)
    : [];

  return {
    fast_router: sanitizeSlot(obj.fast_router, defaults.fast_router),
    vision_computer_use: sanitizeSlot(
      obj.vision_computer_use,
      defaults.vision_computer_use
    ),
    configured_providers: Array.from(new Set(configured)),
  };
}
