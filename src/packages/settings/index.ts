import {
  buildDefaultAuditLogPage,
  buildDefaultMemorySettingsSnapshot,
  buildDefaultSafetySettingsSnapshot,
  buildDefaultSnapshot,
  buildDefaultVoiceprintSnapshot,
  hasConfiguredKey,
  listApiKeyProviders,
  listCategoryLocks,
  listProviders,
  listSttProviders,
  listTtsProviders,
  normalizeAuditQuery,
  validateAuditPurgeRequest,
  validateMemorySettings,
  validateSlot,
  validateSlots,
  validateSpeech,
} from "./lib/model.ts";
import type {
  ApiKeyProviderId,
  ApiKeyProviderMetadata,
  AuditLogEntry,
  AuditLogPage,
  AuditLogQuery,
  AuditPurgeRequest,
  AuditPurgeResult,
  AuditPurgeScope,
  ByokSettingsSnapshot,
  CategoryLockId,
  CategoryLockMetadata,
  CategoryLocksSnapshot,
  LlmSlotConfig,
  MemorySettingsSnapshot,
  ProviderId,
  ProviderMetadata,
  SafetySettingsSnapshot,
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
  AuditLogEntry,
  AuditLogPage,
  AuditLogQuery,
  AuditPurgeRequest,
  AuditPurgeResult,
  AuditPurgeScope,
  ByokSettingsSnapshot,
  CategoryLockId,
  CategoryLockMetadata,
  CategoryLocksSnapshot,
  LlmSlotConfig,
  MemorySettingsSnapshot,
  ProviderId,
  ProviderMetadata,
  SafetySettingsSnapshot,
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

/** Returns default Session Memory settings (300-second idle timeout). */
export function createDefaultMemorySettingsSnapshot(): MemorySettingsSnapshot {
  return buildDefaultMemorySettingsSnapshot();
}

/** Validates Session Memory timeout bounds. */
export function validateMemorySettingsConfig(memory: MemorySettingsSnapshot): {
  valid: boolean;
  error: string | null;
} {
  const res = validateMemorySettings(memory);
  return { valid: res.valid, error: res.error };
}

/** Returns an empty Audit Log query page before hydration. */
export function createEmptyAuditLogPage(): AuditLogPage {
  return buildDefaultAuditLogPage();
}

/** Normalizes Audit Log search and filter parameters. */
export function normalizeAuditLogQuery(
  query: AuditLogQuery = {}
): AuditLogQuery {
  return normalizeAuditQuery(query);
}

/** Validates an Owner Audit Log purge request (all or date_range). */
export function validateAuditPurge(request: AuditPurgeRequest): {
  valid: boolean;
  error: string | null;
} {
  const res = validateAuditPurgeRequest(request);
  return { valid: res.valid, error: res.error };
}
