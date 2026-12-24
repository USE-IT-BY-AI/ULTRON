import {
  canCompleteOnboarding,
  type CredentialSlotId,
  type CredentialSlotReport,
  type CredentialValidationSnapshot,
  type CredentialValidationStatus,
  type OnboardingSettingsSnapshot,
  type OnboardingStepDefinition,
  type OnboardingStepId,
  type ShortcutPackItemStatus,
  type ShortcutRisk,
  type ShortcutsPackInstallResult,
  type ShortcutsPackStatus,
  type TccDiagnosticsSnapshot,
  type TccPermissionId,
  type TccPermissionReport,
  type TccSettingsPane,
  type TccStatus,
  type TccSubCheck,
} from "./lib/model.ts";

export {
  ONBOARDING_STEPS,
  buildDefaultOnboardingSettings as createDefaultOnboardingSettings,
  buildDefaultShortcutsPackStatus as createDefaultShortcutsPackStatus,
  buildDefaultTccDiagnostics as createDefaultTccDiagnostics,
  canCompleteOnboarding,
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
  ShortcutRisk,
  ShortcutsPackInstallResult,
  ShortcutsPackStatus,
  TccDiagnosticsSnapshot,
  TccPermissionId,
  TccPermissionReport,
  TccSettingsPane,
  TccStatus,
  TccSubCheck,
};

export interface OnboardingReadiness {
  readonly canComplete: boolean;
  readonly blockingMessage: string | null;
}

/** Evaluates onboarding completion readiness and explains the next blocking requirement. */
export function evaluateOnboardingReadiness(
  screenPrivacyAcknowledged: boolean,
  credentialsValidated: boolean
): OnboardingReadiness {
  if (canCompleteOnboarding(screenPrivacyAcknowledged, credentialsValidated)) {
    return { canComplete: true, blockingMessage: null };
  }
  return {
    canComplete: false,
    blockingMessage: !screenPrivacyAcknowledged
      ? "Acknowledge Screen Privacy in Step 2 to finish."
      : "Validate your BYOK API keys above to finish.",
  };
}
