export type UpdateCheckState =
  | "idle"
  | "not_configured"
  | "up_to_date"
  | "available"
  | "installing"
  | "installed"
  | "error";

export interface UpdateInfo {
  readonly version: string;
  readonly current_version: string;
  readonly body: string | null;
  readonly pub_date: string | null;
}

export interface UpdateStatusSnapshot {
  readonly state: UpdateCheckState;
  readonly current_version: string;
  readonly available_update: UpdateInfo | null;
  readonly message: string;
  readonly restart_required: boolean;
  readonly auto_install_enabled: false;
}

export interface PrivacySettingsSnapshot {
  readonly crash_reporting_enabled: boolean;
  readonly default_telemetry_enabled: false;
}

export interface ScrubbedCrashReport {
  readonly app_version: string;
  readonly os_version: string;
  readonly arch: string;
  readonly component: string;
  readonly error_kind: string;
  readonly message: string;
  readonly backtrace_frames: readonly string[];
  readonly timestamp_utc_hour: string | null;
  readonly stripped_fields: readonly string[];
}

const UPDATE_STATES = new Set<UpdateCheckState>([
  "idle",
  "not_configured",
  "up_to_date",
  "available",
  "installing",
  "installed",
  "error",
]);

export function buildDefaultUpdateStatusSnapshot(): UpdateStatusSnapshot {
  return {
    state: "idle",
    current_version: "0.1.0",
    available_update: null,
    message:
      "Updates are never installed automatically. Check manually when ready.",
    restart_required: false,
    auto_install_enabled: false,
  };
}

function sanitizeUpdateInfo(raw: unknown): UpdateInfo | null {
  if (typeof raw !== "object" || raw === null) {
    return null;
  }
  const obj = raw as Record<string, unknown>;
  const version = typeof obj.version === "string" ? obj.version.trim() : "";
  if (!version) {
    return null;
  }
  const currentVersion =
    typeof obj.current_version === "string" ? obj.current_version.trim() : "";
  return {
    version,
    current_version: currentVersion,
    body: typeof obj.body === "string" ? obj.body : null,
    pub_date: typeof obj.pub_date === "string" ? obj.pub_date : null,
  };
}

export function sanitizeUpdateStatusSnapshot(
  raw: unknown
): UpdateStatusSnapshot {
  const defaults = buildDefaultUpdateStatusSnapshot();
  if (typeof raw !== "object" || raw === null) {
    return defaults;
  }
  const obj = raw as Record<string, unknown>;
  const rawState = obj.state;
  const state: UpdateCheckState =
    typeof rawState === "string" &&
    UPDATE_STATES.has(rawState as UpdateCheckState)
      ? (rawState as UpdateCheckState)
      : "idle";
  const currentVersion =
    typeof obj.current_version === "string" && obj.current_version.trim()
      ? obj.current_version.trim()
      : defaults.current_version;
  const message =
    typeof obj.message === "string" && obj.message.trim()
      ? obj.message.trim()
      : defaults.message;
  return {
    state,
    current_version: currentVersion,
    available_update: sanitizeUpdateInfo(obj.available_update),
    message,
    restart_required: Boolean(obj.restart_required),
    auto_install_enabled: false,
  };
}

export function buildDefaultPrivacySettingsSnapshot(): PrivacySettingsSnapshot {
  return {
    crash_reporting_enabled: false,
    default_telemetry_enabled: false,
  };
}

export function sanitizePrivacySettingsSnapshot(
  raw: unknown
): PrivacySettingsSnapshot {
  if (typeof raw !== "object" || raw === null) {
    return buildDefaultPrivacySettingsSnapshot();
  }
  const obj = raw as Record<string, unknown>;
  return {
    crash_reporting_enabled: Boolean(obj.crash_reporting_enabled),
    default_telemetry_enabled: false,
  };
}

export function sanitizeScrubbedCrashReport(raw: unknown): ScrubbedCrashReport {
  if (typeof raw !== "object" || raw === null) {
    return {
      app_version: "",
      os_version: "",
      arch: "",
      component: "other",
      error_kind: "unknown",
      message: "",
      backtrace_frames: [],
      timestamp_utc_hour: null,
      stripped_fields: [],
    };
  }
  const obj = raw as Record<string, unknown>;
  const toStringArray = (val: unknown): string[] =>
    Array.isArray(val)
      ? val.filter((item): item is string => typeof item === "string")
      : [];
  return {
    app_version: typeof obj.app_version === "string" ? obj.app_version : "",
    os_version: typeof obj.os_version === "string" ? obj.os_version : "",
    arch: typeof obj.arch === "string" ? obj.arch : "",
    component: typeof obj.component === "string" ? obj.component : "other",
    error_kind: typeof obj.error_kind === "string" ? obj.error_kind : "unknown",
    message: typeof obj.message === "string" ? obj.message : "",
    backtrace_frames: toStringArray(obj.backtrace_frames),
    timestamp_utc_hour:
      typeof obj.timestamp_utc_hour === "string"
        ? obj.timestamp_utc_hour
        : null,
    stripped_fields: toStringArray(obj.stripped_fields),
  };
}
