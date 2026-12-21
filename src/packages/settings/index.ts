import {
  buildDefaultSafetySettingsSnapshot,
  buildDefaultSnapshot,
  buildDefaultVoiceprintSnapshot,
  listApiKeyProviders,
  listCategoryLocks,
  listProviders,
  listSttProviders,
  listTtsProviders,
  validateSafetySettings,
  validateSlot,
  validateSpeech,
  type ApiKeyProviderId,
  type ApiKeyProviderMetadata,
  type ByokSettingsSnapshot,
  type CategoryLockId,
  type CategoryLockMetadata,
  type CategoryLocksSnapshot,
  type LlmSlotConfig,
  type ProviderId,
  type ProviderMetadata,
  type SafetySettingsSnapshot,
  type SafetyValidationResult,
  type SlotValidationResult,
  type SttConfig,
  type SttProviderId,
  type SttProviderMetadata,
  type TtsConfig,
  type TtsProviderId,
  type TtsProviderMetadata,
  type VoiceprintSnapshot,
  type VoiceprintStatusId,
} from "./lib/model.ts";

export type {
  ApiKeyProviderId,
  ApiKeyProviderMetadata,
  ByokSettingsSnapshot,
  CategoryLockId,
  CategoryLockMetadata,
  CategoryLocksSnapshot,
  LlmSlotConfig,
  ProviderId,
  ProviderMetadata,
  SafetySettingsSnapshot,
  SafetyValidationResult,
  SlotValidationResult,
  SttConfig,
  SttProviderId,
  SttProviderMetadata,
  TtsConfig,
  TtsProviderId,
  TtsProviderMetadata,
  VoiceprintSnapshot,
  VoiceprintStatusId,
};

/** Returns metadata for all supported BYOK LLM providers. */
export function getSupportedProviders(): readonly ProviderMetadata[] {
  return listProviders();
}

/** Returns all API-key providers managed in macOS Keychain (LLM + ElevenLabs TTS). */
export function getApiKeyProviders(): readonly ApiKeyProviderMetadata[] {
  return listApiKeyProviders();
}

/** Returns supported batch Cloud STT providers (Whisper-large-v3-turbo). */
export function getSupportedSttProviders(): readonly SttProviderMetadata[] {
  return listSttProviders();
}

/** Returns supported TTS providers (offline Piper default + optional Cloud TTS). */
export function getSupportedTtsProviders(): readonly TtsProviderMetadata[] {
  return listTtsProviders();
}

/** Returns the default dual-slot + speech BYOK snapshot before hydration. */
export function createDefaultSettingsSnapshot(): ByokSettingsSnapshot {
  return buildDefaultSnapshot();
}

/** Returns the default Owner Voiceprint enrollment snapshot before hydration. */
export function createDefaultVoiceprintSnapshot(): VoiceprintSnapshot {
  return buildDefaultVoiceprintSnapshot();
}

/** Returns all opt-in Sensitive Category Lock definitions. */
export function getCategoryLockMetadata(): readonly CategoryLockMetadata[] {
  return listCategoryLocks();
}

/** Returns default Safety Settings (all Category Locks off, Touch ID disabled). */
export function createDefaultSafetySettingsSnapshot(): SafetySettingsSnapshot {
  return buildDefaultSafetySettingsSnapshot();
}

/** Validates and normalizes custom keywords, Voiceprint thresholds, Kill Switch hotkey, Touch ID, and locks. */
export function validateSafetySettingsConfig(
  safety: SafetySettingsSnapshot
): SafetyValidationResult {
  return validateSafetySettings(safety);
}

/** Validates and normalizes a single LLM slot configuration. */
export function validateSlotConfig(slot: LlmSlotConfig): SlotValidationResult {
  return validateSlot(slot);
}

/** Validates both Fast/Router and Vision/Computer Use slot configurations together. */
export function validateDualSlots(
  fastRouter: LlmSlotConfig,
  visionComputerUse: LlmSlotConfig
): { valid: boolean; error: string | null } {
  const fastCheck = validateSlot(fastRouter);
  if (!fastCheck.valid) {
    return { valid: false, error: `Fast / Router: ${fastCheck.error}` };
  }
  const visionCheck = validateSlot(visionComputerUse);
  if (!visionCheck.valid) {
    return {
      valid: false,
      error: `Vision / Computer Use: ${visionCheck.error}`,
    };
  }
  return { valid: true, error: null };
}

/** Validates Cloud STT and offline/cloud TTS selections. */
export function validateSpeechConfig(
  stt: SttConfig,
  tts: TtsConfig
): { valid: boolean; error: string | null } {
  const check = validateSpeech(stt, tts);
  return { valid: check.valid, error: check.error };
}

/** Returns true when a provider currently has an API key stored in the Keychain. */
export function isProviderKeyConfigured(
  snapshot: ByokSettingsSnapshot,
  provider: ApiKeyProviderId
): boolean {
  return snapshot.configured_providers.includes(provider);
}
