import type {
  AuditLogPage,
  AuditLogQuery,
  AuditPurgeRequest,
  AuditPurgeResult,
  MemorySettingsSnapshot,
} from "./auditModel.ts";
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
  | "purge_audit_logs";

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

export async function invokeSettingsCommand(
  invokeFn: SettingsInvokeFn,
  command: SettingsCommandName,
  args?: Record<string, unknown>
): Promise<unknown> {
  return invokeFn(command, args);
}
