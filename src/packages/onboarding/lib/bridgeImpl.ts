import {
  isTccSettingsPane,
  sanitizeCredentialValidation,
  sanitizeOnboardingSettings,
  sanitizeShortcutsPackInstallResult,
  sanitizeShortcutsPackStatus,
  sanitizeTccDiagnostics,
  type CredentialValidationSnapshot,
  type OnboardingSettingsSnapshot,
  type ShortcutsPackInstallResult,
  type ShortcutsPackStatus,
  type TccDiagnosticsSnapshot,
  type TccSettingsPane,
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

function assertAllowedPane(pane: TccSettingsPane): TccSettingsPane {
  if (!isTccSettingsPane(pane)) {
    throw new Error(`Unsupported macOS System Settings pane: ${String(pane)}`);
  }
  return pane;
}

/** Builds a typed Onboarding & Diagnostics IPC client with strict pane checks and response sanitization. */
export function createOnboardingClientImpl(
  invokeFn: OnboardingInvokeFn
): OnboardingClient {
  const invokeCommand = (
    command: OnboardingCommandName,
    args?: Record<string, unknown>
  ): Promise<unknown> => invokeFn(command, args);

  return {
    async getTccDiagnostics(): Promise<TccDiagnosticsSnapshot> {
      return sanitizeTccDiagnostics(await invokeCommand("get_tcc_diagnostics"));
    },

    async openTccSettingsPane(pane: TccSettingsPane): Promise<void> {
      await invokeCommand("open_tcc_settings_pane", {
        pane: assertAllowedPane(pane),
      });
    },

    async requestTccPermission(
      pane: TccSettingsPane
    ): Promise<TccDiagnosticsSnapshot> {
      return sanitizeTccDiagnostics(
        await invokeCommand("request_tcc_permission", {
          pane: assertAllowedPane(pane),
        })
      );
    },

    async getShortcutsPackStatus(): Promise<ShortcutsPackStatus> {
      return sanitizeShortcutsPackStatus(
        await invokeCommand("get_shortcuts_pack_status")
      );
    },

    async installShortcutsPack(
      options = {}
    ): Promise<ShortcutsPackInstallResult> {
      const names = options.names ? Array.from(options.names) : null;
      return sanitizeShortcutsPackInstallResult(
        await invokeCommand("install_shortcuts_pack", {
          names,
          includeInstalled: Boolean(options.includeInstalled),
        })
      );
    },

    async validateByokCredentials(): Promise<CredentialValidationSnapshot> {
      return sanitizeCredentialValidation(
        await invokeCommand("validate_byok_credentials")
      );
    },

    async getOnboardingSettings(): Promise<OnboardingSettingsSnapshot> {
      return sanitizeOnboardingSettings(
        await invokeCommand("get_onboarding_settings")
      );
    },

    async setScreenPrivacyAcknowledged(
      acknowledged: boolean
    ): Promise<OnboardingSettingsSnapshot> {
      return sanitizeOnboardingSettings(
        await invokeCommand("set_screen_privacy_acknowledged", {
          acknowledged: Boolean(acknowledged),
        })
      );
    },

    async completeOnboarding(
      screenPrivacyAcknowledged: boolean,
      credentialsValidated: boolean
    ): Promise<OnboardingSettingsSnapshot> {
      if (!screenPrivacyAcknowledged) {
        throw new Error(
          "Please acknowledge the Screen Privacy disclosure before completing setup."
        );
      }
      if (!credentialsValidated) {
        throw new Error(
          "Please validate your BYOK API keys before completing setup."
        );
      }
      return sanitizeOnboardingSettings(
        await invokeCommand("complete_onboarding", {
          screenPrivacyAcknowledged: true,
          credentialsValidated: true,
        })
      );
    },

    async openOnboardingWindow(): Promise<void> {
      await invokeCommand("open_onboarding_window");
    },

    async closeOnboardingWindow(): Promise<void> {
      await invokeCommand("close_onboarding_window");
    },
  };
}
