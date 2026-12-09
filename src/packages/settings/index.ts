import {
  buildDefaultSnapshot,
  buildDefaultVoiceprintSnapshot,
  hasConfiguredKey,
  listApiKeyProviders,
  listProviders,
  listSttProviders,
  listTtsProviders,
  validateSlot,
  validateSlots,
  validateSpeech,
} from "./lib/model.ts";
import type {
  ApiKeyProviderId,
  ApiKeyProviderMetadata,
  ByokSettingsSnapshot,
  LlmSlotConfig,
  ProviderId,
  ProviderMetadata,
  SlotValidationResult,
  SttConfig,
  SttProviderId,
  SttProviderMetadata,
  TtsConfig,
  TtsProviderId,
  TtsProviderMetadata,
  VoiceprintSnapshot,
  VoiceprintStatusId,
} from "./lib/model.ts";

export type {
  ApiKeyProviderId,
  ApiKeyProviderMetadata,
  ByokSettingsSnapshot,
  LlmSlotConfig,
  ProviderId,
  ProviderMetadata,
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

/** Validates and normalizes a single LLM slot configuration. */
export function validateSlotConfig(slot: LlmSlotConfig): SlotValidationResult {
  return validateSlot(slot);
}

/** Validates both Fast/Router and Vision/Computer Use slot configurations. */
export function validateDualSlots(
  fastRouter: LlmSlotConfig,
  visionComputerUse: LlmSlotConfig
): { valid: boolean; error: string | null } {
  return validateSlots(fastRouter, visionComputerUse);
}

/** Validates Cloud STT and offline/cloud TTS selections. */
export function validateSpeechConfig(
  stt: SttConfig,
  tts: TtsConfig
): { valid: boolean; error: string | null } {
  return validateSpeech(stt, tts);
}

/** Returns true when a provider currently has an API key stored in the Keychain. */
export function isProviderKeyConfigured(
  snapshot: ByokSettingsSnapshot,
  provider: ApiKeyProviderId
): boolean {
  return hasConfiguredKey(snapshot, provider);
}
