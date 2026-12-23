export type OnboardingStepId =
  "permissions" | "privacy" | "shortcuts" | "voiceprint" | "byok";

export interface OnboardingStepDefinition {
  readonly id: OnboardingStepId;
  readonly index: number;
  readonly title: string;
  readonly subtitle: string;
}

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

export type TccPermissionId =
  | "microphone"
  | "accessibility"
  | "input_monitoring"
  | "screen_recording"
  | "automation"
  | "calendar_reminders_contacts";

export type TccSettingsPane =
  | "privacy_microphone"
  | "privacy_accessibility"
  | "privacy_listen_event"
  | "privacy_screen_capture"
  | "privacy_automation"
  | "privacy_calendars"
  | "privacy_reminders"
  | "privacy_contacts";

export type TccStatus =
  | "granted"
  | "denied"
  | "not_determined"
  | "needs_reauth"
  | "restart_required"
  | "partial";

export interface TccSubCheck {
  readonly id: string;
  readonly label: string;
  readonly status: TccStatus;
  readonly pane: TccSettingsPane;
  readonly settings_url: string;
  readonly detail: string;
}

export interface TccPermissionReport {
  readonly id: TccPermissionId;
  readonly title: string;
  readonly summary: string;
  readonly status: TccStatus;
  readonly pane: TccSettingsPane;
  readonly settings_url: string;
  readonly requires_restart: boolean;
  readonly can_request_natively: boolean;
  readonly guidance_en: string;
  readonly guidance_ar: string;
  readonly error_code: number | null;
  readonly sub_checks: readonly TccSubCheck[];
}

export interface TccDiagnosticsSnapshot {
  readonly permissions: readonly TccPermissionReport[];
  readonly all_granted: boolean;
  readonly input_monitoring_restart_required: boolean;
  readonly screen_recording_reauth_required: boolean;
}

export type ShortcutRisk = "safe" | "sensitive";

export interface ShortcutPackItemStatus {
  readonly name: string;
  readonly file: string;
  readonly domain: string;
  readonly risk: ShortcutRisk;
  readonly description_en: string;
  readonly description_ar: string;
  readonly installed: boolean;
  readonly bundled_available: boolean;
}

export interface ShortcutsPackStatus {
  readonly pack_name: string;
  readonly version: string;
  readonly bundled_dir: string;
  readonly total_count: number;
  readonly installed_count: number;
  readonly missing_count: number;
  readonly items: readonly ShortcutPackItemStatus[];
  readonly list_error: string | null;
}

export interface ShortcutsPackInstallResult {
  readonly opened_names: readonly string[];
  readonly skipped_already_installed: readonly string[];
  readonly missing_bundle_files: readonly string[];
  readonly status: ShortcutsPackStatus;
}

export type CredentialSlotId = "fast_router" | "vision_computer_use" | "stt";

export type CredentialValidationStatus =
  | "valid"
  | "missing_key"
  | "invalid_key"
  | "rate_limited"
  | "unreachable"
  | "provider_error";

export interface CredentialSlotReport {
  readonly slot: CredentialSlotId;
  readonly provider: string;
  readonly model: string;
  readonly status: CredentialValidationStatus;
  readonly message: string;
  readonly http_status: number | null;
}

export interface CredentialValidationSnapshot {
  readonly slots: readonly CredentialSlotReport[];
  readonly all_valid: boolean;
}

export interface OnboardingSettingsSnapshot {
  readonly onboarding_completed: boolean;
  readonly screen_privacy_acknowledged: boolean;
}

const TCC_PERMISSION_SET = new Set<string>([
  "microphone",
  "accessibility",
  "input_monitoring",
  "screen_recording",
  "automation",
  "calendar_reminders_contacts",
]);

const TCC_PANE_SET = new Set<string>([
  "privacy_microphone",
  "privacy_accessibility",
  "privacy_listen_event",
  "privacy_screen_capture",
  "privacy_automation",
  "privacy_calendars",
  "privacy_reminders",
  "privacy_contacts",
]);

const TCC_STATUS_SET = new Set<string>([
  "granted",
  "denied",
  "not_determined",
  "needs_reauth",
  "restart_required",
  "partial",
]);

const CREDENTIAL_SLOT_SET = new Set<string>([
  "fast_router",
  "vision_computer_use",
  "stt",
]);

const CREDENTIAL_STATUS_SET = new Set<string>([
  "valid",
  "missing_key",
  "invalid_key",
  "rate_limited",
  "unreachable",
  "provider_error",
]);

function readString(raw: unknown, fallback = ""): string {
  return typeof raw === "string" ? raw : fallback;
}

function readNullableString(raw: unknown): string | null {
  return typeof raw === "string" && raw.trim().length > 0 ? raw : null;
}

function readNullableNumber(raw: unknown): number | null {
  return typeof raw === "number" && Number.isFinite(raw) ? raw : null;
}

function isTccPermissionId(raw: unknown): raw is TccPermissionId {
  return typeof raw === "string" && TCC_PERMISSION_SET.has(raw);
}

export function isTccSettingsPane(raw: unknown): raw is TccSettingsPane {
  return typeof raw === "string" && TCC_PANE_SET.has(raw);
}

function isTccStatus(raw: unknown): raw is TccStatus {
  return typeof raw === "string" && TCC_STATUS_SET.has(raw);
}

function isCredentialSlotId(raw: unknown): raw is CredentialSlotId {
  return typeof raw === "string" && CREDENTIAL_SLOT_SET.has(raw);
}

function isCredentialValidationStatus(
  raw: unknown
): raw is CredentialValidationStatus {
  return typeof raw === "string" && CREDENTIAL_STATUS_SET.has(raw);
}

export function buildDefaultTccDiagnostics(): TccDiagnosticsSnapshot {
  return {
    permissions: [],
    all_granted: false,
    input_monitoring_restart_required: false,
    screen_recording_reauth_required: false,
  };
}

export function buildDefaultShortcutsPackStatus(): ShortcutsPackStatus {
  return {
    pack_name: "ULTRON Shortcuts Pack",
    version: "1.0.0",
    bundled_dir: "assets/shortcuts",
    total_count: 0,
    installed_count: 0,
    missing_count: 0,
    items: [],
    list_error: null,
  };
}

export function buildDefaultOnboardingSettings(): OnboardingSettingsSnapshot {
  return {
    onboarding_completed: false,
    screen_privacy_acknowledged: false,
  };
}

function sanitizeSubCheck(raw: unknown): TccSubCheck | null {
  if (typeof raw !== "object" || raw === null) {
    return null;
  }
  const obj = raw as Record<string, unknown>;
  if (!isTccSettingsPane(obj.pane)) {
    return null;
  }
  return {
    id: readString(obj.id),
    label: readString(obj.label),
    status: isTccStatus(obj.status) ? obj.status : "not_determined",
    pane: obj.pane,
    settings_url: readString(obj.settings_url),
    detail: readString(obj.detail),
  };
}

function sanitizePermissionReport(raw: unknown): TccPermissionReport | null {
  if (typeof raw !== "object" || raw === null) {
    return null;
  }
  const obj = raw as Record<string, unknown>;
  if (!isTccPermissionId(obj.id) || !isTccSettingsPane(obj.pane)) {
    return null;
  }
  const subChecks = Array.isArray(obj.sub_checks)
    ? obj.sub_checks
        .map(sanitizeSubCheck)
        .filter((item): item is TccSubCheck => item !== null)
    : [];
  return {
    id: obj.id,
    title: readString(obj.title),
    summary: readString(obj.summary),
    status: isTccStatus(obj.status) ? obj.status : "not_determined",
    pane: obj.pane,
    settings_url: readString(obj.settings_url),
    requires_restart: Boolean(obj.requires_restart),
    can_request_natively: Boolean(obj.can_request_natively),
    guidance_en: readString(obj.guidance_en),
    guidance_ar: readString(obj.guidance_ar),
    error_code: readNullableNumber(obj.error_code),
    sub_checks: subChecks,
  };
}

export function sanitizeTccDiagnostics(raw: unknown): TccDiagnosticsSnapshot {
  const defaults = buildDefaultTccDiagnostics();
  if (typeof raw !== "object" || raw === null) {
    return defaults;
  }
  const obj = raw as Record<string, unknown>;
  const permissions = Array.isArray(obj.permissions)
    ? obj.permissions
        .map(sanitizePermissionReport)
        .filter((item): item is TccPermissionReport => item !== null)
    : [];
  return {
    permissions,
    all_granted: Boolean(obj.all_granted),
    input_monitoring_restart_required: Boolean(
      obj.input_monitoring_restart_required
    ),
    screen_recording_reauth_required: Boolean(
      obj.screen_recording_reauth_required
    ),
  };
}

function sanitizeShortcutItem(raw: unknown): ShortcutPackItemStatus | null {
  if (typeof raw !== "object" || raw === null) {
    return null;
  }
  const obj = raw as Record<string, unknown>;
  const name = readString(obj.name).trim();
  if (!name) {
    return null;
  }
  return {
    name,
    file: readString(obj.file),
    domain: readString(obj.domain),
    risk: obj.risk === "sensitive" ? "sensitive" : "safe",
    description_en: readString(obj.description_en),
    description_ar: readString(obj.description_ar),
    installed: Boolean(obj.installed),
    bundled_available: Boolean(obj.bundled_available),
  };
}

export function sanitizeShortcutsPackStatus(raw: unknown): ShortcutsPackStatus {
  const defaults = buildDefaultShortcutsPackStatus();
  if (typeof raw !== "object" || raw === null) {
    return defaults;
  }
  const obj = raw as Record<string, unknown>;
  const items = Array.isArray(obj.items)
    ? obj.items
        .map(sanitizeShortcutItem)
        .filter((item): item is ShortcutPackItemStatus => item !== null)
    : [];
  const installedCount = items.filter((item) => item.installed).length;
  const totalCount = items.length;
  return {
    pack_name: readString(obj.pack_name, defaults.pack_name),
    version: readString(obj.version, defaults.version),
    bundled_dir: readString(obj.bundled_dir, defaults.bundled_dir),
    total_count: totalCount,
    installed_count: installedCount,
    missing_count: Math.max(0, totalCount - installedCount),
    items,
    list_error: readNullableString(obj.list_error),
  };
}

export function sanitizeShortcutsPackInstallResult(
  raw: unknown
): ShortcutsPackInstallResult {
  if (typeof raw !== "object" || raw === null) {
    return {
      opened_names: [],
      skipped_already_installed: [],
      missing_bundle_files: [],
      status: buildDefaultShortcutsPackStatus(),
    };
  }
  const obj = raw as Record<string, unknown>;
  const readList = (value: unknown): string[] =>
    Array.isArray(value)
      ? value.filter((item): item is string => typeof item === "string")
      : [];
  return {
    opened_names: readList(obj.opened_names),
    skipped_already_installed: readList(obj.skipped_already_installed),
    missing_bundle_files: readList(obj.missing_bundle_files),
    status: sanitizeShortcutsPackStatus(obj.status),
  };
}

function sanitizeCredentialSlotReport(
  raw: unknown
): CredentialSlotReport | null {
  if (typeof raw !== "object" || raw === null) {
    return null;
  }
  const obj = raw as Record<string, unknown>;
  if (!isCredentialSlotId(obj.slot)) {
    return null;
  }
  return {
    slot: obj.slot,
    provider: readString(obj.provider),
    model: readString(obj.model),
    status: isCredentialValidationStatus(obj.status)
      ? obj.status
      : "provider_error",
    message: readString(obj.message),
    http_status: readNullableNumber(obj.http_status),
  };
}

export function sanitizeCredentialValidation(
  raw: unknown
): CredentialValidationSnapshot {
  if (typeof raw !== "object" || raw === null) {
    return { slots: [], all_valid: false };
  }
  const obj = raw as Record<string, unknown>;
  const slots = Array.isArray(obj.slots)
    ? obj.slots
        .map(sanitizeCredentialSlotReport)
        .filter((item): item is CredentialSlotReport => item !== null)
    : [];
  return {
    slots,
    all_valid: Boolean(obj.all_valid),
  };
}

export function sanitizeOnboardingSettings(
  raw: unknown
): OnboardingSettingsSnapshot {
  const defaults = buildDefaultOnboardingSettings();
  if (typeof raw !== "object" || raw === null) {
    return defaults;
  }
  const obj = raw as Record<string, unknown>;
  return {
    onboarding_completed: Boolean(obj.onboarding_completed),
    screen_privacy_acknowledged: Boolean(obj.screen_privacy_acknowledged),
  };
}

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

export function canCompleteOnboarding(
  screenPrivacyAcknowledged: boolean,
  credentialsValidated = false
): boolean {
  return screenPrivacyAcknowledged && credentialsValidated;
}
