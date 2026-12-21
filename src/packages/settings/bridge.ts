import {
  normalizeAuditQuery,
  sanitizeAuditLogPage,
  sanitizeAuditPurgeResult,
  sanitizeMemorySettingsSnapshot,
  validateAuditPurgeRequest,
  validateMemorySettings,
  type AuditLogPage,
  type AuditLogQuery,
  type AuditPurgeRequest,
  type AuditPurgeResult,
  type MemorySettingsSnapshot,
} from "./lib/auditModel.ts";
import {
  sanitizeSafetySettingsSnapshot,
  sanitizeSnapshot,
  sanitizeVoiceprintSnapshot,
  validateSafetySettings,
  validateSlots,
  validateSpeech,
  type ApiKeyProviderId,
  type LlmSlotConfig,
  type SafetySettingsSnapshot,
  type SttConfig,
  type TtsConfig,
  type VoiceprintSnapshot,
} from "./lib/model.ts";
import {
  invokeSettingsCommand,
  type SettingsClient,
  type SettingsInvokeFn,
} from "./lib/bridgeImpl.ts";

export type { SettingsClient, SettingsInvokeFn };

function requireValid<T>(
  check: { valid: boolean; error: string | null },
  value: T | null | undefined,
  fallbackMessage: string
): T {
  if (!check.valid || value === null || value === undefined) {
    throw new Error(check.error ?? fallbackMessage);
  }
  return value;
}

/**
 * Creates a typed Settings IPC client bound to a Tauri invoke function.
 * All mutating calls validate & normalize inputs before crossing the IPC seam
 * and sanitize every response returned from Rust.
 */
export function createSettingsClient(
  invokeFn: SettingsInvokeFn
): SettingsClient {
  return {
    async getSettings() {
      return sanitizeSnapshot(
        await invokeSettingsCommand(invokeFn, "get_byok_settings")
      );
    },

    async updateSlots(
      fastRouter: LlmSlotConfig,
      visionComputerUse: LlmSlotConfig
    ) {
      const check = validateSlots(fastRouter, visionComputerUse);
      const validFast = requireValid(
        check,
        check.fastRouter,
        "Invalid LLM slot configuration."
      );
      const validVision = requireValid(
        check,
        check.visionComputerUse,
        "Invalid LLM slot configuration."
      );
      return sanitizeSnapshot(
        await invokeSettingsCommand(invokeFn, "update_byok_slots", {
          fastRouter: validFast,
          visionComputerUse: validVision,
        })
      );
    },

    async updateSpeech(stt: SttConfig, tts: TtsConfig) {
      const check = validateSpeech(stt, tts);
      const validStt = requireValid(
        check,
        check.stt,
        "Invalid speech configuration."
      );
      const validTts = requireValid(
        check,
        check.tts,
        "Invalid speech configuration."
      );
      return sanitizeSnapshot(
        await invokeSettingsCommand(invokeFn, "update_speech_settings", {
          stt: validStt,
          tts: validTts,
        })
      );
    },

    async setProviderApiKey(provider: ApiKeyProviderId, apiKey: string) {
      const trimmed = apiKey.trim();
      if (!trimmed) {
        throw new Error("API key cannot be empty or whitespace.");
      }
      return sanitizeSnapshot(
        await invokeSettingsCommand(invokeFn, "set_provider_api_key", {
          provider,
          apiKey: trimmed,
        })
      );
    },

    async removeProviderApiKey(provider: ApiKeyProviderId) {
      return sanitizeSnapshot(
        await invokeSettingsCommand(invokeFn, "remove_provider_api_key", {
          provider,
        })
      );
    },

    async getVoiceprintStatus(): Promise<VoiceprintSnapshot> {
      return sanitizeVoiceprintSnapshot(
        await invokeSettingsCommand(invokeFn, "get_voiceprint_status")
      );
    },

    async recordVoiceprintPhrase(): Promise<VoiceprintSnapshot> {
      return sanitizeVoiceprintSnapshot(
        await invokeSettingsCommand(invokeFn, "record_voiceprint_phrase")
      );
    },

    async cancelVoiceprintEnrollment(): Promise<VoiceprintSnapshot> {
      return sanitizeVoiceprintSnapshot(
        await invokeSettingsCommand(invokeFn, "cancel_voiceprint_enrollment")
      );
    },

    async skipVoiceprintEnrollment(): Promise<VoiceprintSnapshot> {
      return sanitizeVoiceprintSnapshot(
        await invokeSettingsCommand(invokeFn, "skip_voiceprint_enrollment")
      );
    },

    async clearVoiceprintEnrollment(): Promise<VoiceprintSnapshot> {
      return sanitizeVoiceprintSnapshot(
        await invokeSettingsCommand(invokeFn, "clear_voiceprint_enrollment")
      );
    },

    async getSafetySettings(): Promise<SafetySettingsSnapshot> {
      return sanitizeSafetySettingsSnapshot(
        await invokeSettingsCommand(invokeFn, "get_safety_settings")
      );
    },

    async updateSafetySettings(
      safety: SafetySettingsSnapshot
    ): Promise<SafetySettingsSnapshot> {
      const check = validateSafetySettings(safety);
      const normalized = requireValid(
        check,
        check.normalized,
        "Invalid safety settings configuration."
      );
      return sanitizeSafetySettingsSnapshot(
        await invokeSettingsCommand(invokeFn, "update_safety_settings", {
          safety: normalized,
        })
      );
    },

    async getMemorySettings(): Promise<MemorySettingsSnapshot> {
      return sanitizeMemorySettingsSnapshot(
        await invokeSettingsCommand(invokeFn, "get_memory_settings")
      );
    },

    async updateMemorySettings(
      memory: MemorySettingsSnapshot
    ): Promise<MemorySettingsSnapshot> {
      const check = validateMemorySettings(memory);
      const normalized = requireValid(
        check,
        check.normalized,
        "Invalid session memory settings."
      );
      return sanitizeMemorySettingsSnapshot(
        await invokeSettingsCommand(invokeFn, "update_memory_settings", {
          memory: normalized,
        })
      );
    },

    async queryAuditLogs(query: AuditLogQuery = {}): Promise<AuditLogPage> {
      return sanitizeAuditLogPage(
        await invokeSettingsCommand(invokeFn, "query_audit_logs", {
          query: normalizeAuditQuery(query),
        })
      );
    },

    async purgeAuditLogs(
      request: AuditPurgeRequest
    ): Promise<AuditPurgeResult> {
      const check = validateAuditPurgeRequest(request);
      const normalized = requireValid(
        check,
        check.normalized,
        "Invalid audit purge request."
      );
      return sanitizeAuditPurgeResult(
        await invokeSettingsCommand(invokeFn, "purge_audit_logs", {
          request: normalized,
        })
      );
    },
  };
}
