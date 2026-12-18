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
} from "./model.ts";
import type {
  ApiKeyProviderId,
  ByokSettingsSnapshot,
  LlmSlotConfig,
  SafetySettingsSnapshot,
  SttConfig,
  TtsConfig,
  VoiceprintSnapshot,
} from "./model.ts";

export type SettingsInvokeFn = <T = unknown>(
  command: string,
  args?: Record<string, unknown>
) => Promise<T>;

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
}

export function buildSettingsClient(
  invokeFn: SettingsInvokeFn
): SettingsClient {
  return {
    async getSettings() {
      const raw = await invokeFn("get_byok_settings");
      return sanitizeSnapshot(raw);
    },

    async updateSlots(fastRouter, visionComputerUse) {
      const check = validateSlots(fastRouter, visionComputerUse);
      if (!check.valid || !check.fastRouter || !check.visionComputerUse) {
        throw new Error(check.error ?? "Invalid LLM slot configuration.");
      }

      const raw = await invokeFn("update_byok_slots", {
        fastRouter: check.fastRouter,
        visionComputerUse: check.visionComputerUse,
      });
      return sanitizeSnapshot(raw);
    },

    async updateSpeech(stt, tts) {
      const check = validateSpeech(stt, tts);
      if (!check.valid || !check.stt || !check.tts) {
        throw new Error(check.error ?? "Invalid speech configuration.");
      }

      const raw = await invokeFn("update_speech_settings", {
        stt: check.stt,
        tts: check.tts,
      });
      return sanitizeSnapshot(raw);
    },

    async setProviderApiKey(provider, apiKey) {
      const trimmed = apiKey.trim();
      if (!trimmed) {
        throw new Error("API key cannot be empty or whitespace.");
      }
      const raw = await invokeFn("set_provider_api_key", {
        provider,
        apiKey: trimmed,
      });
      return sanitizeSnapshot(raw);
    },

    async removeProviderApiKey(provider) {
      const raw = await invokeFn("remove_provider_api_key", { provider });
      return sanitizeSnapshot(raw);
    },

    async getVoiceprintStatus() {
      const raw = await invokeFn("get_voiceprint_status");
      return sanitizeVoiceprintSnapshot(raw);
    },

    async recordVoiceprintPhrase() {
      const raw = await invokeFn("record_voiceprint_phrase");
      return sanitizeVoiceprintSnapshot(raw);
    },

    async cancelVoiceprintEnrollment() {
      const raw = await invokeFn("cancel_voiceprint_enrollment");
      return sanitizeVoiceprintSnapshot(raw);
    },

    async skipVoiceprintEnrollment() {
      const raw = await invokeFn("skip_voiceprint_enrollment");
      return sanitizeVoiceprintSnapshot(raw);
    },

    async clearVoiceprintEnrollment() {
      const raw = await invokeFn("clear_voiceprint_enrollment");
      return sanitizeVoiceprintSnapshot(raw);
    },

    async getSafetySettings() {
      const raw = await invokeFn("get_safety_settings");
      return sanitizeSafetySettingsSnapshot(raw);
    },

    async updateSafetySettings(safety) {
      const check = validateSafetySettings(safety);
      if (!check.valid || !check.normalized) {
        throw new Error(
          check.error ?? "Invalid safety settings configuration."
        );
      }
      const raw = await invokeFn("update_safety_settings", {
        safety: check.normalized,
      });
      return sanitizeSafetySettingsSnapshot(raw);
    },

    async getMemorySettings() {
      const raw = await invokeFn("get_memory_settings");
      return sanitizeMemorySettingsSnapshot(raw);
    },

    async updateMemorySettings(memory) {
      const check = validateMemorySettings(memory);
      if (!check.valid || !check.normalized) {
        throw new Error(check.error ?? "Invalid session memory settings.");
      }
      const raw = await invokeFn("update_memory_settings", {
        memory: check.normalized,
      });
      return sanitizeMemorySettingsSnapshot(raw);
    },

    async queryAuditLogs(query = {}) {
      const normalized = normalizeAuditQuery(query);
      const raw = await invokeFn("query_audit_logs", { query: normalized });
      return sanitizeAuditLogPage(raw);
    },

    async purgeAuditLogs(request) {
      const check = validateAuditPurgeRequest(request);
      if (!check.valid || !check.normalized) {
        throw new Error(check.error ?? "Invalid audit purge request.");
      }
      const raw = await invokeFn("purge_audit_logs", {
        request: check.normalized,
      });
      return sanitizeAuditPurgeResult(raw);
    },
  };
}
