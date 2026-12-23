import type { SettingsClient } from "./bridge.ts";
import {
  buildDefaultPrivacySettingsSnapshot,
  buildDefaultUpdateStatusSnapshot,
  sanitizePrivacySettingsSnapshot,
  sanitizeScrubbedCrashReport,
  sanitizeUpdateStatusSnapshot,
  type PrivacySettingsSnapshot,
  type ScrubbedCrashReport,
  type UpdateStatusSnapshot,
} from "./lib/updatesModel.ts";

export {
  buildDefaultPrivacySettingsSnapshot as createDefaultPrivacySettingsSnapshot,
  buildDefaultUpdateStatusSnapshot as createDefaultUpdateStatusSnapshot,
  sanitizePrivacySettingsSnapshot,
  sanitizeScrubbedCrashReport,
  sanitizeUpdateStatusSnapshot,
  type PrivacySettingsSnapshot,
  type ScrubbedCrashReport,
  type UpdateStatusSnapshot,
};

export interface UpdatesPrivacyState {
  readonly update: UpdateStatusSnapshot;
  readonly privacy: PrivacySettingsSnapshot;
  readonly previewReport: ScrubbedCrashReport | null;
}

export interface UpdatesPrivacyFeedback {
  readonly statusMessage: string;
  readonly errorMessage: string | null;
}

export interface UpdatesPrivacyController {
  getState(): UpdatesPrivacyState;
  hydrate(): Promise<UpdatesPrivacyState>;
  checkForUpdates(): Promise<{
    state: UpdatesPrivacyState;
    feedback: UpdatesPrivacyFeedback;
  }>;
  approveAndInstall(version: string): Promise<{
    state: UpdatesPrivacyState;
    feedback: UpdatesPrivacyFeedback;
  }>;
  dismissUpdate(): Promise<{
    state: UpdatesPrivacyState;
    feedback: UpdatesPrivacyFeedback;
  }>;
  setCrashReporting(enabled: boolean): Promise<{
    state: UpdatesPrivacyState;
    feedback: UpdatesPrivacyFeedback;
  }>;
  previewCrashReport(): Promise<{
    state: UpdatesPrivacyState;
    feedback: UpdatesPrivacyFeedback;
  }>;
}

/** Manages Owner-approved signed updates and opt-in scrubbed crash reporting state. */
export function createUpdatesPrivacyController(
  client: Pick<
    SettingsClient,
    | "getUpdateStatus"
    | "checkForUpdates"
    | "installApprovedUpdate"
    | "dismissUpdate"
    | "getPrivacySettings"
    | "updatePrivacySettings"
    | "previewScrubbedCrashReport"
  >
): UpdatesPrivacyController {
  let state: UpdatesPrivacyState = {
    update: buildDefaultUpdateStatusSnapshot(),
    privacy: buildDefaultPrivacySettingsSnapshot(),
    previewReport: null,
  };

  const setState = (
    patch: Partial<UpdatesPrivacyState>
  ): UpdatesPrivacyState => {
    state = { ...state, ...patch };
    return state;
  };

  return {
    getState() {
      return state;
    },

    async hydrate() {
      const [update, privacy] = await Promise.all([
        client
          .getUpdateStatus()
          .catch(() => buildDefaultUpdateStatusSnapshot()),
        client
          .getPrivacySettings()
          .catch(() => buildDefaultPrivacySettingsSnapshot()),
      ]);
      return setState({ update, privacy });
    },

    async checkForUpdates() {
      const update = await client.checkForUpdates();
      const next = setState({ update });
      return {
        state: next,
        feedback: { statusMessage: update.message, errorMessage: null },
      };
    },

    async approveAndInstall(version: string) {
      const update = await client.installApprovedUpdate(version, true);
      const next = setState({ update });
      return {
        state: next,
        feedback: { statusMessage: update.message, errorMessage: null },
      };
    },

    async dismissUpdate() {
      const update = await client.dismissUpdate();
      const next = setState({ update });
      return {
        state: next,
        feedback: {
          statusMessage: "Dismissed pending update notification.",
          errorMessage: null,
        },
      };
    },

    async setCrashReporting(enabled: boolean) {
      const privacy = await client.updatePrivacySettings(enabled);
      const next = setState({ privacy });
      return {
        state: next,
        feedback: {
          statusMessage: privacy.crash_reporting_enabled
            ? "Enabled opt-in scrubbed crash reporting (telemetry remains off)."
            : "Disabled crash reporting (zero telemetry).",
          errorMessage: null,
        },
      };
    },

    async previewCrashReport() {
      const previewReport = await client.previewScrubbedCrashReport();
      const next = setState({ previewReport });
      return {
        state: next,
        feedback: {
          statusMessage: "Loaded sample scrubbed crash report preview.",
          errorMessage: null,
        },
      };
    },
  };
}
