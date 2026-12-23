import {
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
} from "./lib/model.ts";
import type {
  OnboardingClient,
  OnboardingCommandName,
  OnboardingInvokeFn,
} from "./lib/bridgeImpl.ts";

export type { OnboardingClient, OnboardingInvokeFn };

const ALLOWED_PANES = new Set<TccSettingsPane>([
  "privacy_microphone",
  "privacy_accessibility",
  "privacy_listen_event",
  "privacy_screen_capture",
  "privacy_automation",
  "privacy_calendars",
  "privacy_reminders",
  "privacy_contacts",
]);

function assertAllowedPane(pane: TccSettingsPane): TccSettingsPane {
  if (!ALLOWED_PANES.has(pane)) {
    throw new Error(`Unsupported macOS System Settings pane: ${String(pane)}`);
  }
  return pane;
}

/** Creates a typed Onboarding & Diagnostics IPC client with strict input checks and response sanitization. */
export function createOnboardingClient(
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
      screenPrivacyAcknowledged: boolean
    ): Promise<OnboardingSettingsSnapshot> {
      if (!screenPrivacyAcknowledged) {
        throw new Error(
          "Please acknowledge the Screen Privacy disclosure before completing setup."
        );
      }
      return sanitizeOnboardingSettings(
        await invokeCommand("complete_onboarding", {
          screenPrivacyAcknowledged: true,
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
