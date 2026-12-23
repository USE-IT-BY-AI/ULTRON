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
import type {
  PrivacySettingsSnapshot,
  ScrubbedCrashReport,
  UpdateStatusSnapshot,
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
