import {
  AUDIT_OUTCOME_OPTIONS,
  AUDIT_VOICEPRINT_OPTIONS,
  DEFAULT_SESSION_TIMEOUT_SECONDS,
  MAX_SESSION_TIMEOUT_SECONDS,
  MIN_SESSION_TIMEOUT_SECONDS,
  validateAuditPurgeRequest,
  validateMemorySettings,
  type AuditDateRange,
  type AuditLogEntry,
  type AuditLogPage,
  type AuditLogQuery,
  type AuditOutcomeOption,
  type AuditPurgeRequest,
  type AuditPurgeResult,
  type AuditPurgeScope,
  type AuditVoiceprintOption,
  type MemorySettingsSnapshot,
} from "./lib/auditModel.ts";
import {
  buildAuditWorkspaceController,
  type AuditActionFeedback,
  type AuditFilterDraft,
  type AuditWorkspaceController,
  type AuditWorkspaceState,
} from "./lib/auditController.ts";
import type { SettingsClient } from "./lib/bridgeImpl.ts";

export {
  AUDIT_OUTCOME_OPTIONS,
  AUDIT_VOICEPRINT_OPTIONS,
  DEFAULT_SESSION_TIMEOUT_SECONDS,
  MAX_SESSION_TIMEOUT_SECONDS,
  MIN_SESSION_TIMEOUT_SECONDS,
  validateAuditPurgeRequest,
  validateMemorySettings,
};

export type {
  AuditActionFeedback,
  AuditDateRange,
  AuditFilterDraft,
  AuditLogEntry,
  AuditLogPage,
  AuditLogQuery,
  AuditOutcomeOption,
  AuditPurgeRequest,
  AuditPurgeResult,
  AuditPurgeScope,
  AuditVoiceprintOption,
  AuditWorkspaceController,
  AuditWorkspaceState,
  MemorySettingsSnapshot,
};

/** Creates a stateful controller managing Session Memory timeout & Owner Audit Log search/filter/purge. */
export function createAuditWorkspaceController(
  client: Pick<
    SettingsClient,
    | "getMemorySettings"
    | "updateMemorySettings"
    | "queryAuditLogs"
    | "purgeAuditLogs"
  >
): AuditWorkspaceController {
  return buildAuditWorkspaceController(client);
}
