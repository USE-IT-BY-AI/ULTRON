import {
  createDefaultVoiceprintSnapshot,
  type VoiceprintSnapshot,
} from "../settings/index.ts";
import { ONBOARDING_STEPS, canCompleteOnboarding } from "./index.ts";
import {
  buildDefaultOnboardingSettings,
  buildDefaultShortcutsPackStatus,
  buildDefaultTccDiagnostics,
  type CredentialValidationSnapshot,
  type OnboardingSettingsSnapshot,
  type OnboardingStepId,
  type ShortcutsPackStatus,
  type TccDiagnosticsSnapshot,
  type TccSettingsPane,
} from "./lib/model.ts";
import type { OnboardingClient } from "./lib/bridgeImpl.ts";

export type VoiceprintWizardSnapshot = VoiceprintSnapshot;

export interface OnboardingVoiceprintGateway {
  getVoiceprintStatus(): Promise<VoiceprintWizardSnapshot>;
  recordVoiceprintPhrase(): Promise<VoiceprintWizardSnapshot>;
  cancelVoiceprintEnrollment(): Promise<VoiceprintWizardSnapshot>;
  skipVoiceprintEnrollment(): Promise<VoiceprintWizardSnapshot>;
}

export interface OnboardingWizardState {
  readonly currentStep: OnboardingStepId;
  readonly tcc: TccDiagnosticsSnapshot;
  readonly onboarding: OnboardingSettingsSnapshot;
  readonly shortcuts: ShortcutsPackStatus;
  readonly voiceprint: VoiceprintWizardSnapshot;
  readonly voiceprintUnavailable: boolean;
  readonly credentialCheck: CredentialValidationSnapshot | null;
  readonly busy: boolean;
  readonly statusMessage: string | null;
  readonly errorMessage: string | null;
}

export interface OnboardingStepResult {
  readonly ok: boolean;
  readonly errorMessage: string | null;
}

export interface OnboardingController {
  getState(): OnboardingWizardState;
  subscribe(listener: (state: OnboardingWizardState) => void): () => void;
  hydrate(): Promise<OnboardingWizardState>;
  goToStep(step: OnboardingStepId): OnboardingWizardState;
  nextStep(): OnboardingWizardState;
  prevStep(): OnboardingWizardState;
  refreshTcc(): Promise<OnboardingWizardState>;
  requestTccPermission(pane: TccSettingsPane): Promise<OnboardingStepResult>;
  openTccSettingsPane(pane: TccSettingsPane): Promise<OnboardingStepResult>;
  setScreenPrivacyAcknowledged(
    acknowledged: boolean
  ): Promise<OnboardingStepResult>;
  refreshShortcuts(): Promise<OnboardingWizardState>;
  installMissingShortcuts(): Promise<OnboardingStepResult>;
  reinstallShortcut(name: string): Promise<OnboardingStepResult>;
  recordVoiceprintPhrase(): Promise<OnboardingStepResult>;
  cancelVoiceprintEnrollment(): Promise<OnboardingStepResult>;
  skipVoiceprintEnrollment(): Promise<OnboardingStepResult>;
  validateCredentials(): Promise<OnboardingStepResult>;
  invalidateCredentialCheck(): OnboardingWizardState;
  completeAndClose(): Promise<OnboardingStepResult>;
}

const DEFAULT_VOICEPRINT: VoiceprintWizardSnapshot =
  createDefaultVoiceprintSnapshot();

/**
 * Coordinates the 5-step macOS 15 Onboarding wizard without eagerly spawning
 * the Python Sidecar or loading WeSpeaker CAM++.
 */
export function createOnboardingController(
  onboardingClient: OnboardingClient,
  voiceprintGateway: OnboardingVoiceprintGateway
): OnboardingController {
  let state: OnboardingWizardState = {
    currentStep: ONBOARDING_STEPS[0].id,
    tcc: buildDefaultTccDiagnostics(),
    onboarding: buildDefaultOnboardingSettings(),
    shortcuts: buildDefaultShortcutsPackStatus(),
    voiceprint: DEFAULT_VOICEPRINT,
    voiceprintUnavailable: false,
    credentialCheck: null,
    busy: false,
    statusMessage: null,
    errorMessage: null,
  };
  const listeners = new Set<(next: OnboardingWizardState) => void>();

  const emit = (
    patch: Partial<OnboardingWizardState>
  ): OnboardingWizardState => {
    state = { ...state, ...patch };
    for (const listener of listeners) {
      listener(state);
    }
    return state;
  };

  const runAction = async (
    work: () => Promise<Partial<OnboardingWizardState>>
  ): Promise<OnboardingStepResult> => {
    emit({ busy: true, errorMessage: null });
    try {
      const patch = await work();
      emit({ ...patch, busy: false });
      return { ok: true, errorMessage: null };
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      emit({ busy: false, statusMessage: null, errorMessage: msg });
      return { ok: false, errorMessage: msg };
    }
  };

  const stepIndex = () =>
    Math.max(
      0,
      ONBOARDING_STEPS.findIndex((s) => s.id === state.currentStep)
    );

  return {
    getState() {
      return state;
    },

    subscribe(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },

    async hydrate() {
      emit({ busy: true, errorMessage: null });
      const [tccRes, onboardingRes, shortcutsRes, vpRes] =
        await Promise.allSettled([
          onboardingClient.getTccDiagnostics(),
          onboardingClient.getOnboardingSettings(),
          onboardingClient.getShortcutsPackStatus(),
          voiceprintGateway.getVoiceprintStatus(),
        ]);

      const errors: string[] = [];
      if (tccRes.status === "rejected") {
        errors.push(`TCC check failed: ${String(tccRes.reason)}`);
      }
      if (onboardingRes.status === "rejected") {
        errors.push(
          `Onboarding settings failed: ${String(onboardingRes.reason)}`
        );
      }
      if (shortcutsRes.status === "rejected") {
        errors.push(`Shortcuts check failed: ${String(shortcutsRes.reason)}`);
      }
      return emit({
        busy: false,
        tcc:
          tccRes.status === "fulfilled"
            ? tccRes.value
            : buildDefaultTccDiagnostics(),
        onboarding:
          onboardingRes.status === "fulfilled"
            ? onboardingRes.value
            : buildDefaultOnboardingSettings(),
        shortcuts:
          shortcutsRes.status === "fulfilled"
            ? shortcutsRes.value
            : buildDefaultShortcutsPackStatus(),
        voiceprint:
          vpRes.status === "fulfilled" ? vpRes.value : DEFAULT_VOICEPRINT,
        voiceprintUnavailable: vpRes.status === "rejected",
        errorMessage: errors.length > 0 ? errors.join(" | ") : null,
      });
    },

    goToStep(step) {
      return emit({ currentStep: step, errorMessage: null });
    },

    nextStep() {
      const next = Math.min(ONBOARDING_STEPS.length - 1, stepIndex() + 1);
      return emit({
        currentStep: ONBOARDING_STEPS[next].id,
        errorMessage: null,
      });
    },

    prevStep() {
      const prev = Math.max(0, stepIndex() - 1);
      return emit({
        currentStep: ONBOARDING_STEPS[prev].id,
        errorMessage: null,
      });
    },

    async refreshTcc() {
      await runAction(async () => {
        const tcc = await onboardingClient.getTccDiagnostics();
        return {
          tcc,
          statusMessage: tcc.all_granted
            ? "All 6 macOS 15 TCC permissions are granted."
            : "Refreshed macOS 15 TCC diagnostics.",
        };
      });
      return state;
    },

    async requestTccPermission(pane) {
      return runAction(async () => {
        const tcc = await onboardingClient.requestTccPermission(pane);
        return {
          tcc,
          statusMessage:
            "Permission request sent. Check System Settings if macOS does not display a dialog.",
        };
      });
    },

    async openTccSettingsPane(pane) {
      return runAction(async () => {
        await onboardingClient.openTccSettingsPane(pane);
        return {
          statusMessage:
            "Opened System Settings. Return here and click Re-check after changing toggles.",
        };
      });
    },

    async setScreenPrivacyAcknowledged(acknowledged) {
      return runAction(async () => {
        const onboarding =
          await onboardingClient.setScreenPrivacyAcknowledged(acknowledged);
        return {
          onboarding,
          statusMessage: onboarding.screen_privacy_acknowledged
            ? "Screen Privacy disclosure acknowledged."
            : "Screen Privacy acknowledgment cleared.",
        };
      });
    },

    async refreshShortcuts() {
      await runAction(async () => {
        const shortcuts = await onboardingClient.getShortcutsPackStatus();
        return {
          shortcuts,
          statusMessage: `Shortcuts Pack verified: ${shortcuts.installed_count}/${shortcuts.total_count} installed.`,
        };
      });
      return state;
    },

    async installMissingShortcuts() {
      return runAction(async () => {
        const result = await onboardingClient.installShortcutsPack({
          includeInstalled: false,
        });
        const count = result.opened_names.length;
        return {
          shortcuts: result.status,
          statusMessage:
            count === 0
              ? "All bundled ULTRON shortcuts are already installed."
              : `Opened ${count} bundled shortcut(s) in Shortcuts. Click Add in macOS Shortcuts, then press Re-check.`,
        };
      });
    },

    async reinstallShortcut(name) {
      return runAction(async () => {
        const result = await onboardingClient.installShortcutsPack({
          names: [name],
          includeInstalled: true,
        });
        return {
          shortcuts: result.status,
          statusMessage:
            result.opened_names.length > 0
              ? `Opened '${name}' in Shortcuts for installation.`
              : `Bundled file for '${name}' was not found.`,
        };
      });
    },

    async recordVoiceprintPhrase() {
      return runAction(async () => {
        const voiceprint = await voiceprintGateway.recordVoiceprintPhrase();
        const done =
          voiceprint.status === "enrolled" &&
          voiceprint.phrases_recorded >= voiceprint.phrases_required;
        return {
          voiceprint,
          voiceprintUnavailable: false,
          statusMessage: done
            ? "Owner Voiceprint enrolled across 3 phrases. Wake Word is active."
            : `Recorded phrase ${voiceprint.phrases_recorded} of ${voiceprint.phrases_required}.`,
        };
      });
    },

    async cancelVoiceprintEnrollment() {
      return runAction(async () => {
        const voiceprint = await voiceprintGateway.cancelVoiceprintEnrollment();
        return {
          voiceprint,
          statusMessage: "Cancelled in-progress Voiceprint recording.",
        };
      });
    },

    async skipVoiceprintEnrollment() {
      return runAction(async () => {
        const voiceprint = await voiceprintGateway.skipVoiceprintEnrollment();
        return {
          voiceprint,
          voiceprintUnavailable: false,
          statusMessage:
            "Skipped Voiceprint enrollment — ULTRON is set to Push-to-Talk-only mode.",
        };
      });
    },

    async validateCredentials() {
      return runAction(async () => {
        const credentialCheck =
          await onboardingClient.validateByokCredentials();
        return {
          credentialCheck,
          statusMessage: credentialCheck.all_valid
            ? "All configured BYOK credentials validated."
            : "Credential check completed with items needing attention.",
        };
      });
    },

    invalidateCredentialCheck() {
      if (state.credentialCheck === null) {
        return state;
      }
      return emit({ credentialCheck: null });
    },

    async completeAndClose() {
      const credentialsValidated = Boolean(state.credentialCheck?.all_valid);
      if (
        !canCompleteOnboarding(
          state.onboarding.screen_privacy_acknowledged,
          credentialsValidated
        )
      ) {
        const msg = !state.onboarding.screen_privacy_acknowledged
          ? "Acknowledge the Screen Privacy disclosure in Step 2 before finishing Onboarding."
          : "Validate your BYOK API keys in Step 5 before finishing Onboarding.";
        emit({ errorMessage: msg, statusMessage: null });
        return { ok: false, errorMessage: msg };
      }
      return runAction(async () => {
        const onboarding = await onboardingClient.completeOnboarding(
          true,
          true
        );
        await onboardingClient.closeOnboardingWindow();
        return {
          onboarding,
          statusMessage: "Setup complete. ULTRON is ready in the menu bar.",
        };
      });
    },
  };
}
