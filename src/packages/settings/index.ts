import {
  validateSlots,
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

export {
  buildDefaultSafetySettingsSnapshot as createDefaultSafetySettingsSnapshot,
  buildDefaultSnapshot as createDefaultSettingsSnapshot,
  buildDefaultVoiceprintSnapshot as createDefaultVoiceprintSnapshot,
  DEFAULT_COMPUTER_USE_STEP_LIMIT,
  MAX_COMPUTER_USE_STEP_LIMIT,
  MIN_COMPUTER_USE_STEP_LIMIT,
  listApiKeyProviders as getApiKeyProviders,
  listCategoryLocks as getCategoryLockMetadata,
  listProviders as getSupportedProviders,
  listSttProviders as getSupportedSttProviders,
  listTtsProviders as getSupportedTtsProviders,
  validateSafetySettings as validateSafetySettingsConfig,
  validateSlot as validateSlotConfig,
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

/** Validates both Fast/Router and Vision/Computer Use slot configurations together. */
export function validateDualSlots(
  fastRouter: LlmSlotConfig,
  visionComputerUse: LlmSlotConfig
): { valid: boolean; error: string | null } {
  const check = validateSlots(fastRouter, visionComputerUse);
  return { valid: check.valid, error: check.error };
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
