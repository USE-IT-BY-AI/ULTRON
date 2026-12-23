import type {
  CredentialValidationSnapshot,
  OnboardingSettingsSnapshot,
  ShortcutsPackInstallResult,
  ShortcutsPackStatus,
  TccDiagnosticsSnapshot,
  TccSettingsPane,
} from "./model.ts";

export type OnboardingInvokeFn = <T = unknown>(
  command: string,
  args?: Record<string, unknown>
) => Promise<T>;

export type OnboardingCommandName =
  | "get_tcc_diagnostics"
  | "open_tcc_settings_pane"
  | "request_tcc_permission"
  | "get_shortcuts_pack_status"
  | "install_shortcuts_pack"
  | "validate_byok_credentials"
  | "get_onboarding_settings"
  | "set_screen_privacy_acknowledged"
  | "complete_onboarding"
  | "open_onboarding_window"
  | "close_onboarding_window";

export interface OnboardingClient {
  getTccDiagnostics(): Promise<TccDiagnosticsSnapshot>;
  openTccSettingsPane(pane: TccSettingsPane): Promise<void>;
  requestTccPermission(pane: TccSettingsPane): Promise<TccDiagnosticsSnapshot>;
  getShortcutsPackStatus(): Promise<ShortcutsPackStatus>;
  installShortcutsPack(options?: {
    names?: readonly string[];
    includeInstalled?: boolean;
  }): Promise<ShortcutsPackInstallResult>;
  validateByokCredentials(): Promise<CredentialValidationSnapshot>;
  getOnboardingSettings(): Promise<OnboardingSettingsSnapshot>;
  setScreenPrivacyAcknowledged(
    acknowledged: boolean
  ): Promise<OnboardingSettingsSnapshot>;
  completeOnboarding(
    screenPrivacyAcknowledged: boolean,
    credentialsValidated: boolean
  ): Promise<OnboardingSettingsSnapshot>;
  openOnboardingWindow(): Promise<void>;
  closeOnboardingWindow(): Promise<void>;
}
