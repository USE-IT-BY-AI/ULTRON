import {
  buildDefaultOnboardingSettings,
  buildDefaultShortcutsPackStatus,
  buildDefaultTccDiagnostics,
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

export const ONBOARDING_STEPS: readonly OnboardingStepDefinition[] = [
  {
    id: "permissions",
    index: 0,
    title: "macOS 15 Permissions",
    subtitle: "Check all 6 TCC permissions and open System Settings panes.",
  },
  {
    id: "privacy",
    index: 1,
    title: "Screen Privacy",
    subtitle:
      "Review how Computer Use shares screen content with your provider.",
  },
  {
    id: "shortcuts",
    index: 2,
    title: "Shortcuts Pack",
    subtitle: "Install and verify the 15 bundled ULTRON AppIntent shortcuts.",
  },
  {
    id: "voiceprint",
    index: 3,
    title: "Owner Voiceprint",
    subtitle:
      "Enroll 3 spoken phrases for Wake Word, or choose Push-to-Talk only.",
  },
  {
    id: "byok",
    index: 4,
    title: "BYOK API Keys",
    subtitle: "Configure your Keychain API keys and run a live auth check.",
  },
];

/** Returns an empty default onboarding settings snapshot before hydration. */
export function createDefaultOnboardingSettings(): OnboardingSettingsSnapshot {
  return buildDefaultOnboardingSettings();
}

/** Returns an empty default Shortcuts Pack status snapshot before hydration. */
export function createDefaultShortcutsPackStatus(): ShortcutsPackStatus {
  return buildDefaultShortcutsPackStatus();
}

/** Returns an empty default TCC diagnostics snapshot before hydration. */
export function createDefaultTccDiagnostics(): TccDiagnosticsSnapshot {
  return buildDefaultTccDiagnostics();
}

/** Maps a macOS TCC status enum value to a concise UI badge label. */
export function tccStatusLabel(status: TccStatus): string {
  switch (status) {
    case "granted":
      return "Granted";
    case "denied":
      return "Denied";
    case "not_determined":
      return "Not Requested";
    case "needs_reauth":
      return "Re-auth Required (-3801)";
    case "restart_required":
      return "Restart Required";
    case "partial":
      return "Partial Access";
  }
}

/** Enforces that Screen Privacy acknowledgement and live BYOK credential validation precede completion. */
export function canCompleteOnboarding(
  screenPrivacyAcknowledged: boolean,
  credentialsValidated = false
): boolean {
  return screenPrivacyAcknowledged && credentialsValidated;
}
