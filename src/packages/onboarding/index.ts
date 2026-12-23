export {
  ONBOARDING_STEPS,
  buildDefaultOnboardingSettings as createDefaultOnboardingSettings,
  buildDefaultShortcutsPackStatus as createDefaultShortcutsPackStatus,
  buildDefaultTccDiagnostics as createDefaultTccDiagnostics,
  canCompleteOnboarding,
  isTccAttentionStatus,
  tccStatusLabel,
} from "./lib/model.ts";

export type {
  CredentialSlotId,
  CredentialSlotReport,
  CredentialValidationSnapshot,
  CredentialValidationStatus,
  OnboardingSettingsSnapshot,
  OnboardingStepDefinition,
  OnboardingStepId,
  ShortcutPackItemStatus,
  ShortcutsPackInstallResult,
  ShortcutsPackStatus,
  TccDiagnosticsSnapshot,
  TccPermissionId,
  TccPermissionReport,
  TccSettingsPane,
  TccStatus,
  TccSubCheck,
} from "./lib/model.ts";
