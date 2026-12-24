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
} from "./auditModel.ts";
import {
  sanitizeSafetySettingsSnapshot,
  sanitizeSnapshot,
  sanitizeVoiceprintSnapshot,
  validateSafetySettings,
  validateSlots,
  validateSpeech,
  type ApiKeyProviderId,
  type ByokSettingsSnapshot,
  type LlmSlotConfig,
  type SafetySettingsSnapshot,
  type SttConfig,
  type TtsConfig,
  type VoiceprintSnapshot,
} from "./model.ts";
import {
  sanitizePrivacySettingsSnapshot,
  sanitizeScrubbedCrashReport,
  sanitizeUpdateStatusSnapshot,
  type PrivacySettingsSnapshot,
  type ScrubbedCrashReport,
  type UpdateStatusSnapshot,
} from "./updatesModel.ts";

export type SettingsInvokeFn = <T = unknown>(
  command: string,
  args?: Record<string, unknown>
) => Promise<T>;

export type SettingsCommandName =
  | "get_byok_settings"
  | "update_byok_slots"
  | "update_speech_settings"
  | "set_provider_api_key"
  | "remove_provider_api_key"
  | "get_voiceprint_status"
  | "record_voiceprint_phrase"
  | "cancel_voiceprint_enrollment"
  | "skip_voiceprint_enrollment"
  | "clear_voiceprint_enrollment"
  | "get_safety_settings"
  | "update_safety_settings"
  | "get_memory_settings"
  | "update_memory_settings"
  | "query_audit_logs"
  | "purge_audit_logs"
  | "get_update_status"
  | "check_for_updates"
  | "install_approved_update"
  | "dismiss_update"
  | "get_privacy_settings"
  | "update_privacy_settings"
  | "preview_scrubbed_crash_report";

export interface SettingsClient {
  getSettings(): Promise<ByokSettingsSnapshot>;
  updateSlots(
    fastRouter: LlmSlotConfig,
    visionComputerUse: LlmSlotConfig
  ): Promise<ByokSettingsSnapshot>;
  updateSpeech(stt: SttConfig, tts: TtsConfig): Promise<ByokSettingsSnapshot>;
  setProviderApiKey(
    provider: ApiKeyProviderId,
    apiKey: string
  ): Promise<ByokSettingsSnapshot>;
  removeProviderApiKey(
    provider: ApiKeyProviderId
  ): Promise<ByokSettingsSnapshot>;
  getVoiceprintStatus(): Promise<VoiceprintSnapshot>;
  recordVoiceprintPhrase(): Promise<VoiceprintSnapshot>;
  cancelVoiceprintEnrollment(): Promise<VoiceprintSnapshot>;
  skipVoiceprintEnrollment(): Promise<VoiceprintSnapshot>;
  clearVoiceprintEnrollment(): Promise<VoiceprintSnapshot>;
  getSafetySettings(): Promise<SafetySettingsSnapshot>;
  updateSafetySettings(
    safety: SafetySettingsSnapshot
  ): Promise<SafetySettingsSnapshot>;
  getMemorySettings(): Promise<MemorySettingsSnapshot>;
  updateMemorySettings(
    memory: MemorySettingsSnapshot
  ): Promise<MemorySettingsSnapshot>;
  queryAuditLogs(query?: AuditLogQuery): Promise<AuditLogPage>;
  purgeAuditLogs(request: AuditPurgeRequest): Promise<AuditPurgeResult>;
  getUpdateStatus(): Promise<UpdateStatusSnapshot>;
  checkForUpdates(): Promise<UpdateStatusSnapshot>;
  installApprovedUpdate(
    version: string,
    approved: boolean
  ): Promise<UpdateStatusSnapshot>;
  dismissUpdate(): Promise<UpdateStatusSnapshot>;
  getPrivacySettings(): Promise<PrivacySettingsSnapshot>;
  updatePrivacySettings(
    crashReportingEnabled: boolean
  ): Promise<PrivacySettingsSnapshot>;
  previewScrubbedCrashReport(): Promise<ScrubbedCrashReport>;
}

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
 * Builds a typed Settings IPC client with pre-call validation/normalization
 * and strict sanitization of every response returned from Rust.
 */
export function createSettingsClientImpl(
  invokeFn: SettingsInvokeFn
): SettingsClient {
  const invokeCommand = (
    command: SettingsCommandName,
    args?: Record<string, unknown>
  ): Promise<unknown> => invokeFn(command, args);

  return {
    async getSettings() {
      return sanitizeSnapshot(await invokeCommand("get_byok_settings"));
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
        await invokeCommand("update_byok_slots", {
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
        await invokeCommand("update_speech_settings", {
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
        await invokeCommand("set_provider_api_key", {
          provider,
          apiKey: trimmed,
        })
      );
    },

    async removeProviderApiKey(provider: ApiKeyProviderId) {
      return sanitizeSnapshot(
        await invokeCommand("remove_provider_api_key", {
          provider,
        })
      );
    },

    async getVoiceprintStatus(): Promise<VoiceprintSnapshot> {
      return sanitizeVoiceprintSnapshot(
        await invokeCommand("get_voiceprint_status")
      );
    },

    async recordVoiceprintPhrase(): Promise<VoiceprintSnapshot> {
      return sanitizeVoiceprintSnapshot(
        await invokeCommand("record_voiceprint_phrase")
      );
    },

    async cancelVoiceprintEnrollment(): Promise<VoiceprintSnapshot> {
      return sanitizeVoiceprintSnapshot(
        await invokeCommand("cancel_voiceprint_enrollment")
      );
    },

    async skipVoiceprintEnrollment(): Promise<VoiceprintSnapshot> {
      return sanitizeVoiceprintSnapshot(
        await invokeCommand("skip_voiceprint_enrollment")
      );
    },

    async clearVoiceprintEnrollment(): Promise<VoiceprintSnapshot> {
      return sanitizeVoiceprintSnapshot(
        await invokeCommand("clear_voiceprint_enrollment")
      );
    },

    async getSafetySettings(): Promise<SafetySettingsSnapshot> {
      return sanitizeSafetySettingsSnapshot(
        await invokeCommand("get_safety_settings")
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
        await invokeCommand("update_safety_settings", {
          safety: normalized,
        })
      );
    },

    async getMemorySettings(): Promise<MemorySettingsSnapshot> {
      return sanitizeMemorySettingsSnapshot(
        await invokeCommand("get_memory_settings")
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
        await invokeCommand("update_memory_settings", {
          memory: normalized,
        })
      );
    },

    async queryAuditLogs(query: AuditLogQuery = {}): Promise<AuditLogPage> {
      return sanitizeAuditLogPage(
        await invokeCommand("query_audit_logs", {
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
        await invokeCommand("purge_audit_logs", {
          request: normalized,
        })
      );
    },

    async getUpdateStatus(): Promise<UpdateStatusSnapshot> {
      return sanitizeUpdateStatusSnapshot(
        await invokeCommand("get_update_status")
      );
    },

    async checkForUpdates(): Promise<UpdateStatusSnapshot> {
      return sanitizeUpdateStatusSnapshot(
        await invokeCommand("check_for_updates")
      );
    },

    async installApprovedUpdate(
      version: string,
      approved: boolean
    ): Promise<UpdateStatusSnapshot> {
      const target = version.trim();
      if (!approved) {
        throw new Error(
          "Explicit Owner approval is required before installing an update."
        );
      }
      if (!target) {
        throw new Error("Approved update version cannot be empty.");
      }
      return sanitizeUpdateStatusSnapshot(
        await invokeCommand("install_approved_update", {
          version: target,
          approved: true,
        })
      );
    },

    async dismissUpdate(): Promise<UpdateStatusSnapshot> {
      return sanitizeUpdateStatusSnapshot(
        await invokeCommand("dismiss_update")
      );
    },

    async getPrivacySettings(): Promise<PrivacySettingsSnapshot> {
      return sanitizePrivacySettingsSnapshot(
        await invokeCommand("get_privacy_settings")
      );
    },

    async updatePrivacySettings(
      crashReportingEnabled: boolean
    ): Promise<PrivacySettingsSnapshot> {
      return sanitizePrivacySettingsSnapshot(
        await invokeCommand("update_privacy_settings", {
          crashReportingEnabled: Boolean(crashReportingEnabled),
        })
      );
    },

    async previewScrubbedCrashReport(): Promise<ScrubbedCrashReport> {
      return sanitizeScrubbedCrashReport(
        await invokeCommand("preview_scrubbed_crash_report")
      );
    },
  };
}
